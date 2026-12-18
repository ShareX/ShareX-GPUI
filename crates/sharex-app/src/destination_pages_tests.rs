use super::*;
use crate::test_support::temp_dir;
use std::collections::HashSet;

/// The pages, flattened.
fn all_pages() -> impl Iterator<Item = (&'static CategoryDef, &'static PageDef)> {
    CATEGORIES.iter().flat_map(|c| c.pages.iter().map(move |p| (c, p)))
}

/// The page that shows property `name` (`BuildPages`: the first page whose prefixes match, in navigation order).
fn page_of(name: &str) -> Option<&'static str> {
    all_pages().find(|(_, p)| page_members(p).any(|m| m.name == name)).map(|(_, p)| p.id)
}

/// The labels of every editor page `id` builds, with the cards' titles.
fn labels_of(id: &str) -> Vec<String> {
    let (_, def) = page(id).unwrap();
    let mut labels = Vec::new();
    for section in sections(def) {
        match section {
            Section::List { title, accounts } => {
                labels.push(title);
                labels.extend(account_editors(accounts, 0).into_iter().map(|e| e.label));
            }
            Section::Card { title, editors } => {
                labels.push(title);
                labels.extend(editors.into_iter().map(|e| e.label));
            }
        }
    }
    labels
}

#[test]
fn the_navigation_has_the_four_groups_and_47_pages_in_the_csharp_order() {
    let groups: Vec<&str> = CATEGORIES.iter().map(|c| c.id).collect();
    assert_eq!(groups, ["image-uploaders", "text-uploaders", "file-uploaders", "url-shorteners"]);
    let counts: Vec<usize> = CATEGORIES.iter().map(|c| c.pages.len()).collect();
    // C# has 48: Photobucket is removed (D093).
    assert_eq!(counts, [5, 8, 28, 6]);
    let ids: HashSet<&str> = all_pages().map(|(_, p)| p.id).collect();
    assert_eq!(ids.len(), 47, "page ids are unique");
    let first: Vec<&str> = CATEGORIES.iter().map(|c| c.pages[0].id).collect();
    assert_eq!(first, ["imgur", "pastebin", "ftp", "bitly"]);
}

/// Every property a page edits is one `UploadersConfig.json` holds under that name, so an edit lands in the file.
#[test]
fn every_shown_property_is_in_the_settings_json() {
    let json = {
        let _all = sharex_uploaders::oauth::legacy_file_guard();
        serde_json::to_value(UploadersConfig::default()).unwrap()
    };
    let mut missing = Vec::new();
    for (_, def) in all_pages() {
        for section in sections(def) {
            let editors = match section {
                Section::List { accounts, .. } => {
                    assert!(json.get(accounts.property()).is_some_and(Value::is_array), "{}", accounts.property());
                    continue;
                }
                Section::Card { editors, .. } => editors,
            };
            for editor in editors {
                // A class whose value is null is not shown by C# either; its members are checked through a default.
                let parent = at(&json, &editor.path[..editor.path.len() - 1]);
                if parent.is_some_and(|p| !p.is_null()) && at(&json, &editor.path).is_none() {
                    missing.push(format!("{:?}", editor.path));
                }
            }
        }
    }
    assert!(missing.is_empty(), "not in UploadersConfig.json: {missing:?}");
}

/// One known property of each group lands on its page, by the page's prefixes and ignoring case.
#[test]
fn an_image_uploader_property_lands_on_its_page() {
    assert_eq!(page_of("ImgurDirectLink"), Some("imgur"));
    assert_eq!(page_of("VgymeUserKey"), Some("vgyme"));
    assert_eq!(page_of("CheveretoDirectURL"), Some("chevereto"));
}

#[test]
fn a_text_uploader_property_lands_on_its_page() {
    assert_eq!(page_of("Paste_eeEncryptPaste"), Some("paste-ee"));
    assert_eq!(page_of("GistRawURL"), Some("gist"));
    assert_eq!(page_of("PrivateBinSettings"), Some("privatebin"));
}

#[test]
fn a_file_uploader_property_lands_on_its_page() {
    assert_eq!(page_of("B2BucketName"), Some("backblaze-b2"));
    assert_eq!(page_of("FTPSelectedImage"), Some("ftp"));
    assert_eq!(page_of("LocalhostSelectedFiles"), Some("shared-folder"));
    // "Localhostr" is the Hostr page's prefix; the Shared folder page's are longer, so they don't take it.
    assert_eq!(page_of("LocalhostrDirectURL"), Some("hostr"));
    assert_eq!(page_of("LithiioSettings"), Some("lobfile"));
}

#[test]
fn a_url_shortener_property_lands_on_its_page() {
    assert_eq!(page_of("PolrIsSecret"), Some("polr"));
    assert_eq!(page_of("ZeroWidthShortenerToken"), Some("zero-width"));
    assert_eq!(page_of("KuttSettings"), Some("kutt"));
}

/// The prefix match ignores case (`StringComparison.OrdinalIgnoreCase`): "YouTube" takes `YouTubeShowDialog`.
#[test]
fn prefixes_ignore_case() {
    let def = PageDef { id: "x", title: Title::Text("x"), prefixes: &["youtube"] };
    assert!(page_members(&def).any(|m| m.name == "YouTubeShowDialog"));
}

#[test]
fn authentication_and_hidden_members_are_never_shown() {
    for (_, def) in all_pages() {
        for label in labels_of(def.id) {
            let lower = label.to_ascii_lowercase();
            // Only a member named exactly `UserKey` or `Auth_token` is hidden; vgy.me's `VgymeUserKey` shows, as in C#.
            assert!(!lower.contains("oauth"), "{}: {label}", def.id);
        }
    }
    assert!(!labels_of("imageshack").iter().any(|l| l == "Auth token" || l == "Auth Token"));
    assert!(!labels_of("pastebin").iter().any(|l| l == "User Key"));
    assert_eq!(page_of("CustomUploadersList"), None);
    assert_eq!(page_of("MegaSessionID"), None);
}

#[test]
fn the_labels_drop_the_prefix_and_split_words_like_format_label() {
    let labels = labels_of("dropbox");
    // `FormatLabel` splits words and keeps their capitals unless a `DestinationSettings_Field_*` resource names it.
    assert_eq!(labels, ["Settings", "Upload Path", "Auto Create Shareable Link", "Use Direct Link"].map(String::from));
    let b2 = labels_of("backblaze-b2");
    // `DestinationSettings_Field_Application_Key_Id` names this one.
    assert!(b2.contains(&"Application key ID".to_string()), "{b2:?}");
    assert!(labels_of("pastebin").contains(&"Settings".to_string()));
}

#[test]
fn a_page_with_a_class_gets_a_card_titled_settings() {
    let (_, def) = page("kutt").unwrap();
    let titles: Vec<String> = sections(def)
        .into_iter()
        .map(|s| match s {
            Section::Card { title, .. } | Section::List { title, .. } => title,
        })
        .collect();
    assert_eq!(titles, ["Settings"]);
}

#[test]
fn the_shared_folder_page_has_the_account_list_then_its_selections() {
    let (_, def) = page("shared-folder").unwrap();
    let sections = sections(def);
    assert!(matches!(&sections[0], Section::List { accounts: Accounts::SharedFolder, title } if title == "Accounts"));
    let Section::Card { editors, .. } = &sections[1] else { panic!("no settings card") };
    let names: Vec<&str> = editors.iter().map(|e| e.member.name).collect();
    assert_eq!(names, ["LocalhostSelectedImages", "LocalhostSelectedText", "LocalhostSelectedFiles"]);
}

#[test]
fn secrets_are_masked() {
    let (_, def) = page("seafile").unwrap();
    let Some(Section::Card { editors, .. }) = sections(def).into_iter().last() else { panic!() };
    let masked: Vec<&str> = editors.iter().filter(|e| is_secret(e.member)).map(|e| e.member.name).collect();
    assert_eq!(masked, ["SeafileAuthToken", "SeafileEncryptedLibraryPassword", "SeafileSharePassword"]);
}

#[test]
fn an_edit_writes_into_uploaders_config() {
    let mut config = UploadersConfig::default();
    set(&mut config, &[Step::Key("DropboxUploadPath")], Value::String("Shots/%y".into())).unwrap();
    assert_eq!(get_text(&config, &[Step::Key("DropboxUploadPath")]), "Shots/%y");
    set(&mut config, &[Step::Key("KuttSettings"), Step::Key("Domain")], Value::String("k.example".into())).unwrap();
    assert_eq!(get_text(&config, &[Step::Key("KuttSettings"), Step::Key("Domain")]), "k.example");
    set(&mut config, &[Step::Key("GoogleDriveIsPublic")], Value::Bool(true)).unwrap();
    assert!(get_bool(&config, &[Step::Key("GoogleDriveIsPublic")]));
    set_number(&mut config, INT, &[Step::Key("EmailSmtpPort")], 2525.4).unwrap();
    assert_eq!(get_number(&config, &[Step::Key("EmailSmtpPort")]), 2525.0);
}

#[test]
fn a_value_of_the_wrong_type_changes_nothing() {
    let mut config = UploadersConfig::default();
    let before = get(&config, &[Step::Key("EmailSmtpPort")]);
    assert!(set(&mut config, &[Step::Key("EmailSmtpPort")], Value::String("x".into())).is_err());
    assert_eq!(get(&config, &[Step::Key("EmailSmtpPort")]), before);
}

#[test]
fn an_account_edit_writes_the_selected_account() {
    let mut config = UploadersConfig::default();
    Accounts::Ftp.add(&mut config);
    Accounts::Ftp.add(&mut config);
    set(&mut config, &[Step::Key("FTPAccountList"), Step::Index(1), Step::Key("Host")], Value::String("ftp.example".into())).unwrap();
    assert_eq!(config.ftp_account_list[1].host.as_deref(), Some("ftp.example"));
    assert_ne!(config.ftp_account_list[0].host.as_deref(), Some("ftp.example"));
    Accounts::Ftp.duplicate(&mut config, 1);
    assert_eq!(config.ftp_account_list.len(), 3);
    assert_eq!(config.ftp_account_list[2].host.as_deref(), Some("ftp.example"));
    Accounts::Ftp.remove(&mut config, 0);
    assert_eq!(config.ftp_account_list.len(), 2);
}

#[test]
fn a_choice_writes_the_enum_name() {
    let mut config = UploadersConfig::default();
    let index = BOX_ACCESS.index_of("Company");
    set(&mut config, &[Step::Key("BoxShareAccessLevel")], Value::String(BOX_ACCESS.values[index].0.into())).unwrap();
    assert_eq!(get_text(&config, &[Step::Key("BoxShareAccessLevel")]), "Company");
}

#[test]
fn a_selection_out_of_range_shows_the_first_account() {
    let mut config = UploadersConfig::default();
    let path = [Step::Key("FTPSelectedImage")];
    assert_eq!(selected_index(&config, Accounts::Ftp, &path), None);
    Accounts::Ftp.add(&mut config);
    set(&mut config, &path, Value::from(5)).unwrap();
    assert_eq!(selected_index(&config, Accounts::Ftp, &path), Some(0));
}

#[test]
fn removing_ftp_accounts_updates_selected_indices_before_at_after_and_last() {
    let mut config = UploadersConfig::default();
    for _ in 0..4 {
        Accounts::Ftp.add(&mut config);
    }
    config.ftp_selected_image = 0;
    config.ftp_selected_text = 2;
    config.ftp_selected_file = 3;

    // Remove before `text` (2 -> 1) and `file` (3 -> 2), after `image` (0 stays 0).
    Accounts::Ftp.remove(&mut config, 1);
    assert_eq!(config.ftp_account_list.len(), 3);
    assert_eq!((config.ftp_selected_image, config.ftp_selected_text, config.ftp_selected_file), (0, 1, 2));

    // Remove after all selected indices (only when selected < removed): set file = 1, remove 2 -> all stay.
    config.ftp_selected_file = 1;
    Accounts::Ftp.remove(&mut config, 2);
    assert_eq!(config.ftp_account_list.len(), 2);
    assert_eq!((config.ftp_selected_image, config.ftp_selected_text, config.ftp_selected_file), (0, 1, 1));

    // Remove at the tail selected index (index 1, `new_len = 1`): `text` and `file` clamp to 0.
    Accounts::Ftp.remove(&mut config, 1);
    assert_eq!(config.ftp_account_list.len(), 1);
    assert_eq!((config.ftp_selected_image, config.ftp_selected_text, config.ftp_selected_file), (0, 0, 0));

    // Remove the last remaining account (`new_len = 0`): all three become -1.
    Accounts::Ftp.remove(&mut config, 0);
    assert!(config.ftp_account_list.is_empty());
    assert_eq!((config.ftp_selected_image, config.ftp_selected_text, config.ftp_selected_file), (-1, -1, -1));

    // Adding an account back when empty heals -1 back to 0.
    Accounts::Ftp.add(&mut config);
    assert_eq!((config.ftp_selected_image, config.ftp_selected_text, config.ftp_selected_file), (0, 0, 0));
}

#[test]
fn removing_shared_folder_accounts_and_clamping_selections_match_csharp() {
    let mut config = UploadersConfig::default();
    // Empty lists clamp to -1.
    assert!(clamp_selections(&mut config));
    assert_eq!((config.ftp_selected_image, config.ftp_selected_text, config.ftp_selected_file), (-1, -1, -1));
    assert_eq!((config.localhost_selected_images, config.localhost_selected_text, config.localhost_selected_files), (-1, -1, -1));
    assert_eq!(config.pushbullet_settings.selected_device, -1);
    assert!(!clamp_selections(&mut config));

    for _ in 0..3 {
        Accounts::SharedFolder.add(&mut config);
    }
    config.localhost_selected_images = 1;
    config.localhost_selected_text = 2;
    config.localhost_selected_files = 99;
    assert!(clamp_page_selections("shared-folder", &mut config));
    assert_eq!((config.localhost_selected_images, config.localhost_selected_text, config.localhost_selected_files), (1, 2, 0));

    // Remove index 0 (before `images = 1` and `text = 2`, at `files = 0`): shifts `1 -> 0`, `2 -> 1`, keeps `0`.
    Accounts::SharedFolder.remove(&mut config, 0);
    assert_eq!((config.localhost_selected_images, config.localhost_selected_text, config.localhost_selected_files), (0, 1, 0));

    Accounts::SharedFolder.remove(&mut config, 1);
    assert_eq!((config.localhost_selected_images, config.localhost_selected_text, config.localhost_selected_files), (0, 0, 0));

    Accounts::SharedFolder.remove(&mut config, 0);
    assert_eq!((config.localhost_selected_images, config.localhost_selected_text, config.localhost_selected_files), (-1, -1, -1));
}

#[test]
fn set_forgets_edited_legacy_secret_pointer_and_remove_shifts_account_secret_pointers() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let raw = serde_json::json!({
        "VgymeUserKey": "$DPAPIEncrypted$dmd5bWVfa2V5X2Jsb2I=",
        "PrivateBinSettings": {
            "PastePassword": "$DPAPIEncrypted$cGFzdGVfcHdfYmxvYg=="
        },
        "FTPAccountList": [
            {
                "Name": "First",
                "Host": "one.example",
                "Port": 21,
                "Username": "u1",
                "Password": "$DPAPIEncrypted$ZnRwMF9wd19ibG9i",
                "Passphrase": "$DPAPIEncrypted$ZnRwMF9wcF9ibG9i"
            },
            {
                "Name": "Second",
                "Host": "two.example",
                "Port": 22,
                "Username": "u2",
                "Password": "$DPAPIEncrypted$ZnRwMV9wd19ibG9i",
                "Passphrase": "$DPAPIEncrypted$ZnRwMV9wcF9ibG9i"
            }
        ],
        "FTPSelectedImage": 1,
        "FTPSelectedText": 1,
        "FTPSelectedFile": 1
    });
    std::fs::write(&path, serde_json::to_string_pretty(&raw).unwrap()).unwrap();

    let mut config = UploadersConfig::load(&path, None);
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "PrivateBin").is_some());

    // Explicitly clearing an unreadable optional password drops its remembered pointer.
    set(&mut config, &[Step::Key("PrivateBinSettings"), Step::Key("PastePassword")], Value::String(String::new())).unwrap();
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "PrivateBin").is_none());

    // Removing FTP account 0 drops its blobs and shifts account 1's preserved blobs to index 0.
    Accounts::Ftp.remove(&mut config, 0);
    assert_eq!(config.ftp_selected_file, 0);

    config.save(&path, None).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.pointer("/VgymeUserKey").and_then(Value::as_str), Some("$DPAPIEncrypted$dmd5bWVfa2V5X2Jsb2I="));
    assert_eq!(saved.pointer("/PrivateBinSettings/PastePassword").and_then(Value::as_str), Some(""));
    assert_eq!(saved.pointer("/FTPAccountList/0/Host").and_then(Value::as_str), Some("two.example"));
    assert_eq!(saved.pointer("/FTPAccountList/0/Password").and_then(Value::as_str), Some("$DPAPIEncrypted$ZnRwMV9wd19ibG9i"));
    assert_eq!(saved.pointer("/FTPAccountList/0/Passphrase").and_then(Value::as_str), Some("$DPAPIEncrypted$ZnRwMV9wcF9ibG9i"));
    assert!(saved.pointer("/FTPAccountList/1").is_none());
}

/// An edit survives a save of `UploadersConfig.json` and a load of it, as closing and opening ShareX does.
#[test]
fn an_edit_survives_save_and_reload() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let mut config = UploadersConfig::default();
    set(&mut config, &[Step::Key("ImmichURL")], Value::String("https://photos.example".into())).unwrap();
    set(&mut config, &[Step::Key("PolrIsSecret")], Value::Bool(true)).unwrap();
    Accounts::SharedFolder.add(&mut config);
    set(&mut config, &[Step::Key("LocalhostAccountList"), Step::Index(0), Step::Key("Port")], Value::from(8080)).unwrap();
    set(&mut config, &[Step::Key("PrivateBinSettings"), Step::Key("Format")], Value::String("Markdown".into())).unwrap();
    config.save(&path, None).unwrap();

    let loaded = UploadersConfig::load(&path, None);
    assert_eq!(get_text(&loaded, &[Step::Key("ImmichURL")]), "https://photos.example");
    assert!(get_bool(&loaded, &[Step::Key("PolrIsSecret")]));
    assert_eq!(get_number(&loaded, &[Step::Key("LocalhostAccountList"), Step::Index(0), Step::Key("Port")]), 8080.0);
    assert_eq!(get_text(&loaded, &[Step::Key("PrivateBinSettings"), Step::Key("Format")]), "Markdown");
    assert_eq!(get_text(&loaded, &[Step::Key("LocalhostAccountList"), Step::Index(0), Step::Key("RemoteProtocol")]), "file");
}

/// Credentials a page edits are written to `UploadersConfig.json`, as C# ShareX writes them, not to a secret store.
#[test]
fn an_edited_credential_is_saved_in_the_settings_file() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let mut config = UploadersConfig::default();
    set(&mut config, &[Step::Key("ImmichAPIKey")], Value::String("example-key".into())).unwrap();
    config.save(&path, None).unwrap();
    assert_eq!(UploadersConfig::load(&path, None).immich_api_key, "example-key");
}

#[test]
fn choices_use_the_csharp_descriptions() {
    assert_eq!(BOX_ACCESS.labels()[0], "Public - People with the link");
    assert_eq!(S3_STORAGE_CLASS.labels().len(), 4);
}

#[test]
fn set_with_rejects_dpapi_prefix_off_windows_and_allows_encrypted_fields_on_windows() {
    let mut config = UploadersConfig::default();
    let pw_path = [Step::Key("MegaPassword")];
    let err = set_with(&mut config, &pw_path, Value::String("$DPAPIEncrypted$literal".into()), false).unwrap_err();
    assert!(err.contains("$DPAPIEncrypted$"), "{err}");
    assert!(config.mega_password.is_empty());

    // Non-encrypted fields reject the prefix even on Windows so `unprotect_tree` cannot wipe them on reload.
    let url_path = [Step::Key("ImmichURL")];
    assert!(set_with(&mut config, &url_path, Value::String("$DPAPIEncrypted$literal".into()), true).is_err());

    // Encrypted fields on Windows accept the literal prefix and allow uploads before save/restart.
    set_with(&mut config, &pw_path, Value::String("$DPAPIEncrypted$literal".into()), true).unwrap();
    assert_eq!(config.mega_password, "$DPAPIEncrypted$literal");
    assert_eq!(sharex_uploaders::legacy_secrets::refusal(&config, "Mega"), None);
}

#[test]
fn duplicating_and_removing_accounts_preserves_legacy_secret_and_entered_provenance() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let raw = serde_json::json!({
        "FTPAccountList": [
            {
                "Name": "One",
                "Host": "one.example",
                "Port": 21,
                "Username": "u1",
                "Password": "$DPAPIEncrypted$ZnRwMF9wd19ibG9i"
            }
        ],
        "FTPSelectedFile": 0
    });
    std::fs::write(&path, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
    let mut config = UploadersConfig::load(&path, None);

    // Duplicating an FTP account with an unreadable blob preserves its blob and refusal on the copy.
    Accounts::Ftp.duplicate(&mut config, 0);
    assert_eq!(config.ftp_account_list.len(), 2);
    config.ftp_selected_file = 1;
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "FTP").is_some());

    // Entering a `$DPAPIEncrypted$`-prefixed password on Windows (`has_dpapi = true`), duplicating it,
    // and removing the original shifts provenance cleanly to the remaining copy.
    Accounts::SharedFolder.add(&mut config);
    set_with(
        &mut config,
        &[Step::Key("LocalhostAccountList"), Step::Index(0), Step::Key("Password")],
        Value::String("$DPAPIEncrypted$shared-pw".into()),
        true,
    )
    .unwrap();
    Accounts::SharedFolder.duplicate(&mut config, 0);
    assert_eq!(config.localhost_account_list.len(), 2);
    config.localhost_selected_files = 1;
    assert_eq!(sharex_uploaders::legacy_secrets::refusal(&config, "SharedFolder"), None);

    Accounts::SharedFolder.remove(&mut config, 0);
    assert_eq!(config.localhost_account_list.len(), 1);
    assert_eq!(config.localhost_selected_files, 0);
    assert_eq!(sharex_uploaders::legacy_secrets::refusal(&config, "SharedFolder"), None);

    config.save(&path, None).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.pointer("/FTPAccountList/0/Password").and_then(Value::as_str), Some("$DPAPIEncrypted$ZnRwMF9wd19ibG9i"));
    assert_eq!(saved.pointer("/FTPAccountList/1/Password").and_then(Value::as_str), Some("$DPAPIEncrypted$ZnRwMF9wd19ibG9i"));
}

#[test]
fn duplicating_shared_folder_with_unreadable_blob_preserves_blob_and_refuses_upload() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let raw = serde_json::json!({
        "LocalhostAccountList": [
            {
                "Name": "Share",
                "LocalhostRoot": "/tmp/share",
                "Port": 80,
                "UserName": "u1",
                "Password": "$DPAPIEncrypted$c2hhcmVkX3B3X2Jsb2I="
            }
        ],
        "LocalhostSelectedFiles": 0
    });
    std::fs::write(&path, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
    let mut config = UploadersConfig::load(&path, None);

    Accounts::SharedFolder.duplicate(&mut config, 0);
    assert_eq!(config.localhost_account_list.len(), 2);
    config.localhost_selected_files = 1;
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "SharedFolder").is_some());

    config.save(&path, None).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved.pointer("/LocalhostAccountList/0/Password").and_then(Value::as_str),
        Some("$DPAPIEncrypted$c2hhcmVkX3B3X2Jsb2I=")
    );
    assert_eq!(
        saved.pointer("/LocalhostAccountList/1/Password").and_then(Value::as_str),
        Some("$DPAPIEncrypted$c2hhcmVkX3B3X2Jsb2I=")
    );
}

#[test]
fn amazon_s3_page_skips_generic_object_and_applies_endpoint_presets() {
    let (_, def) = page("amazon-s3").unwrap();
    assert!(sections(def).is_empty(), "amazon-s3 uses custom cards instead of generic sections");

    let mut config = UploadersConfig::default();
    let frankfurt = sharex_uploaders::s3::S3_ENDPOINTS
        .iter()
        .position(|e| e.endpoint == "s3.eu-central-1.amazonaws.com")
        .unwrap();
    apply_s3_endpoint(&mut config, frankfurt).unwrap();
    assert_eq!(config.amazon_s3_settings.endpoint.as_deref(), Some("s3.eu-central-1.amazonaws.com"));
    assert_eq!(config.amazon_s3_settings.region.as_deref(), Some("eu-central-1"));

    // Wasabi leaves Region empty so S3 resolves its default rather than keeping a stale region.
    let wasabi = sharex_uploaders::s3::S3_ENDPOINTS
        .iter()
        .position(|e| e.name == "Wasabi")
        .unwrap();
    apply_s3_endpoint(&mut config, wasabi).unwrap();
    assert_eq!(config.amazon_s3_settings.endpoint.as_deref(), Some("s3.wasabisys.com"));
    assert_eq!(config.amazon_s3_settings.region.as_deref(), Some(""));

    assert!(apply_s3_endpoint(&mut config, usize::MAX).is_err());
    assert_eq!(config.amazon_s3_settings.endpoint.as_deref(), Some("s3.wasabisys.com"));
}

#[test]
fn amazon_s3_secret_access_key_handles_dpapi_and_refusal() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let raw = serde_json::json!({
        "AmazonS3Settings": {
            "AccessKeyID": "AKIAEXAMPLE",
            "SecretAccessKey": "$DPAPIEncrypted$czNfc2VjcmV0X2Jsb2I=",
            "Endpoint": "s3.amazonaws.com",
            "Bucket": "shots"
        }
    });
    std::fs::write(&path, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
    let mut config = UploadersConfig::load(&path, None);
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "AmazonS3").is_some());

    let secret_path = [Step::Key("AmazonS3Settings"), Step::Key("SecretAccessKey")];
    assert!(set_with(&mut config, &secret_path, Value::String("$DPAPIEncrypted$new".into()), false).is_err());

    set_with(&mut config, &secret_path, Value::String("plain-secret".into()), false).unwrap();
    assert_eq!(config.amazon_s3_settings.secret_access_key.as_deref(), Some("plain-secret"));
    assert_eq!(sharex_uploaders::legacy_secrets::refusal(&config, "AmazonS3"), None);

    set_with(&mut config, &secret_path, Value::String("$DPAPIEncrypted$dpapi-val".into()), true).unwrap();
    assert_eq!(config.amazon_s3_settings.secret_access_key.as_deref(), Some("$DPAPIEncrypted$dpapi-val"));
    assert_eq!(sharex_uploaders::legacy_secrets::refusal(&config, "AmazonS3"), None);
}

#[test]
fn remote_storage_browser_validation_for_ftp_and_s3() {
    use sharex_uploaders::ftp::{FtpAccount, FtpProtocol};

    let mut ftp = FtpAccount {
        host: Some("files.example".into()),
        port: 21,
        protocol: FtpProtocol::FTP,
        ..Default::default()
    };
    assert!(is_valid_ftp_remote_storage_account(&ftp));
    ftp.port = 0;
    assert!(!is_valid_ftp_remote_storage_account(&ftp));

    let sftp = FtpAccount {
        host: Some("sftp.example".into()),
        port: 22,
        protocol: FtpProtocol::SFTP,
        username: Some("user".into()),
        password: None,
        keypath: Some("/home/user/.ssh/id_ed25519".into()),
        ..Default::default()
    };
    assert!(is_valid_ftp_remote_storage_account(&sftp));
    assert!(!is_valid_ftp_remote_storage_account(&FtpAccount { keypath: None, ..sftp.clone() }));

    let mut config = UploadersConfig::default();
    assert!(!remote_storage_browser_enabled(&config, "ftp", false));
    assert!(!remote_storage_browser_enabled(&config, "ftp", true));
    assert!(!remote_storage_browser_enabled(&config, "amazon-s3", true));
    assert!(!remote_storage_browser_enabled(&config, "imgur", true));

    config.ftp_account_list.push(sftp);
    assert!(!remote_storage_browser_enabled(&config, "ftp", false));
    assert!(remote_storage_browser_enabled(&config, "ftp", true));

    config.amazon_s3_settings.access_key_id = Some("AKIAEXAMPLE".into());
    config.amazon_s3_settings.secret_access_key = Some("secret".into());
    config.amazon_s3_settings.endpoint = Some("s3.amazonaws.com".into());
    config.amazon_s3_settings.bucket = Some("mybucket".into());
    assert!(!remote_storage_browser_enabled(&config, "amazon-s3", false));
    assert!(remote_storage_browser_enabled(&config, "amazon-s3", true));
}

#[test]
fn img_fish_and_shared_folder_pages_match_csharp_cards() {
    let (_, img_fish) = page("img-fish").unwrap();
    let img_fish_sections = sections(img_fish);
    assert_eq!(img_fish_sections.len(), 1);
    let Section::Card { title, editors } = &img_fish_sections[0] else {
        panic!("expected ImgFish Settings card");
    };
    assert_eq!(title, sharex_l10n::tr(s::DestinationSettings_Settings));
    assert_eq!(editors.len(), 2);
    assert!(is_secret(editors[0].member));
    assert_eq!(editors[0].member.name, "APIKey");
    assert_eq!(editors[1].member.name, "FileIDLength");
    assert!(matches!(editors[1].member.kind, Kind::Int { min: 8, max: 32 }));

    let (_, shared) = page("shared-folder").unwrap();
    let shared_sections = sections(shared);
    assert_eq!(shared_sections.len(), 2);
    let Section::List { accounts, .. } = &shared_sections[0] else {
        panic!("expected Shared folder account list");
    };
    assert_eq!(*accounts, Accounts::SharedFolder);
    let account_fields: Vec<&str> = account_editors(Accounts::SharedFolder, 0).iter().map(|e| e.member.name).collect();
    assert_eq!(
        account_fields,
        [
            "Name",
            "LocalhostRoot",
            "Port",
            "UserName",
            "Password",
            "SubFolderPath",
            "HttpHomePath",
            "HttpHomePathAutoAddSubFolderPath",
            "HttpHomePathNoExtension",
            "RemoteProtocol",
        ]
    );
    let Section::Card { title, editors } = &shared_sections[1] else {
        panic!("expected Shared folder selection card");
    };
    assert_eq!(title, sharex_l10n::tr(s::DestinationSettings_Settings));
    let selection_fields: Vec<&str> = editors.iter().map(|e| e.member.name).collect();
    assert_eq!(
        selection_fields,
        ["LocalhostSelectedImages", "LocalhostSelectedText", "LocalhostSelectedFiles"]
    );
}

/// Reads and writes at the top level, in a class (`Object`) and in an account list (`List`, `Selection`) go through the
/// typed property, and leave every other property, and the unknown values, as they were.
#[test]
fn typed_reads_and_writes_cover_top_level_objects_lists_and_selections() {
    let mut config = UploadersConfig::default();
    Accounts::Ftp.add(&mut config);
    Accounts::Ftp.add(&mut config);
    config.other.insert("FutureSetting".into(), Value::from(7));
    config.ftp_account_list.reserve(32);
    let capacity = config.ftp_account_list.capacity();

    // Top level.
    set(&mut config, &[Step::Key("ImmichURL")], Value::String("https://i.example".into())).unwrap();
    assert_eq!(get_text(&config, &[Step::Key("ImmichURL")]), "https://i.example");
    assert_eq!(config.immich_url, "https://i.example");
    // Object.
    set(&mut config, &[Step::Key("PlikSettings"), Step::Key("URL")], Value::String("https://plik.example".into())).unwrap();
    assert_eq!(get_text(&config, &[Step::Key("PlikSettings"), Step::Key("URL")]), "https://plik.example");
    assert_eq!(config.plik_settings.url, "https://plik.example");
    // List: an account's member.
    let host = [Step::Key("FTPAccountList"), Step::Index(1), Step::Key("Host")];
    set(&mut config, &host, Value::String("ftp.example".into())).unwrap();
    assert_eq!(get_text(&config, &host), "ftp.example");
    assert_eq!(config.ftp_account_list[1].host.as_deref(), Some("ftp.example"));
    assert_ne!(config.ftp_account_list[0].host.as_deref(), Some("ftp.example"));
    // Selection.
    let selected = [Step::Key("FTPSelectedText")];
    set(&mut config, &selected, Value::from(1)).unwrap();
    assert_eq!(selected_index(&config, Accounts::Ftp, &selected), Some(1));
    // Refused edits, and edits at a missing place, change nothing.
    assert!(set(&mut config, &[Step::Key("FTPAccountList"), Step::Index(9), Step::Key("Host")], Value::String("x".into())).is_err());
    assert!(set(&mut config, &[Step::Key("PlikSettings"), Step::Key("URL")], Value::from(1)).is_err());
    assert_eq!(config.plik_settings.url, "https://plik.example");
    assert!(set(&mut config, &[], Value::Null).is_err());
    assert!(set(&mut config, &[Step::Index(0)], Value::Null).is_err());
    // Unknown property.
    assert_eq!(get(&config, &[Step::Key("FutureSetting")]), Value::from(7));
    set(&mut config, &[Step::Key("FutureSetting")], Value::from(8)).unwrap();
    assert_eq!(config.other["FutureSetting"], Value::from(8));
    // Properties the edits did not belong to were not rebuilt.
    assert_eq!(config.ftp_account_list.capacity(), capacity);
}

/// An edit in one property forgets only that field's remembered legacy secret; a typed write never rebuilds the others,
/// so the other blobs, in other classes and in other accounts, are still there and still saved as they were.
#[test]
fn typed_writes_keep_the_other_legacy_secrets() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let raw = serde_json::json!({
        "VgymeUserKey": "$DPAPIEncrypted$dmd5bWVfa2V5X2Jsb2I=",
        "PrivateBinSettings": { "PastePassword": "$DPAPIEncrypted$cGFzdGVfcHdfYmxvYg==", "Username": "bin-user" },
        "FTPAccountList": [
            { "Name": "First", "Host": "one.example", "Password": "$DPAPIEncrypted$ZnRwMF9wd19ibG9i" },
            { "Name": "Second", "Host": "two.example", "Password": "$DPAPIEncrypted$ZnRwMV9wd19ibG9i" }
        ]
    });
    std::fs::write(&path, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
    let mut config = UploadersConfig::load(&path, None);

    // Typing in a sibling field, in a non-identity field of another account, and at the top level keeps every blob.
    set(&mut config, &[Step::Key("PrivateBinSettings"), Step::Key("Username")], Value::String("other-user".into())).unwrap();
    set(&mut config, &[Step::Key("FTPAccountList"), Step::Index(1), Step::Key("SubFolderPath")], Value::String("shots".into())).unwrap();
    set(&mut config, &[Step::Key("ImmichURL")], Value::String("https://i.example".into())).unwrap();
    // A wrong-type edit on an encrypted field is rejected and must not drop its preserved blob.
    assert!(set(&mut config, &[Step::Key("PrivateBinSettings"), Step::Key("PastePassword")], Value::from(123)).is_err());
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "PrivateBin").is_some());
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "FTP").is_some());

    // Clearing the blob's own field forgets only that blob.
    set(&mut config, &[Step::Key("FTPAccountList"), Step::Index(0), Step::Key("Password")], Value::String(String::new())).unwrap();
    config.save(&path, None).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.pointer("/VgymeUserKey").and_then(Value::as_str), Some("$DPAPIEncrypted$dmd5bWVfa2V5X2Jsb2I="));
    assert_eq!(saved.pointer("/PrivateBinSettings/PastePassword").and_then(Value::as_str), Some("$DPAPIEncrypted$cGFzdGVfcHdfYmxvYg=="));
    assert_eq!(saved.pointer("/PrivateBinSettings/Username").and_then(Value::as_str), Some("other-user"));
    assert_eq!(saved.pointer("/FTPAccountList/0/Password").and_then(Value::as_str), Some(""));
    assert_eq!(saved.pointer("/FTPAccountList/1/Password").and_then(Value::as_str), Some("$DPAPIEncrypted$ZnRwMV9wd19ibG9i"));
    assert_eq!(saved.pointer("/FTPAccountList/1/SubFolderPath").and_then(Value::as_str), Some("shots"));
}
