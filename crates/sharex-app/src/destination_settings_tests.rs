use crate::destination_pages::{self as pages, Kind, Section};
use sharex_l10n::{tr, uploaders as s};

/// The code lines of a source file, without its comments.
fn code(source: &str) -> String {
    source.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

/// Every text the window can show: its title, the navigation, each page's cards, labels, tooltips and drop-down
/// items, and every resource its account cards use.
fn window_texts() -> Vec<String> {
    let mut texts = vec![tr(s::DestinationSettingsWindow_ShareX_Destination_settings).to_string()];
    for category in pages::CATEGORIES {
        texts.push(tr(category.title).into());
        for def in category.pages {
            texts.push(def.title.text().into());
            for section in pages::sections(def) {
                let editors = match section {
                    Section::List { title, accounts } => {
                        texts.push(title);
                        pages::account_editors(accounts, 0)
                    }
                    Section::Card { title, editors } => {
                        texts.push(title);
                        editors
                    }
                };
                for editor in editors {
                    texts.push(editor.label);
                    texts.extend(editor.member.description.map(|key| sharex_l10n::tr(key).to_string()));
                    if let Kind::Choice(choices) = editor.member.kind {
                        texts.extend(choices.labels());
                    }
                }
            }
        }
    }
    for source in [
        include_str!("destination_settings.rs"),
        include_str!("destination_accounts.rs"),
        include_str!("destination_providers.rs"),
    ] {
        for name in code(source).split("s::").skip(1).map(|rest| rest.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap()) {
            if let Some(text) = sharex_l10n::tr_name(s::CATALOG, name) {
                texts.push(text.into());
            }
        }
        // The literal texts the cards show.
        for literal in code(source).split('"').skip(1).step_by(2) {
            texts.push(literal.into());
        }
    }
    texts
}

/// The first release shows the C# window: nothing in it speaks of destination instances or routes (R008).
#[test]
fn the_window_has_no_instance_or_route_text() {
    let texts = window_texts();
    assert!(texts.len() > 300, "{} texts", texts.len());
    let found: Vec<&String> = texts.iter().filter(|t| {
        let lower = t.to_lowercase();
        lower.contains("instance") || lower.contains("route")
    }).collect();
    // `instance_oauth` is the module the sign-ins run through, not a text.
    let found: Vec<&&String> = found.iter().filter(|t| !t.starts_with("instance_oauth")).collect();
    assert!(found.is_empty(), "{found:?}");
}

/// The window edits `UploadersConfig` alone: it reads and writes no destination instance, route table or route window.
#[test]
fn the_window_never_touches_instances_or_routes() {
    for (file, source) in [
        ("destination_settings.rs", include_str!("destination_settings.rs")),
        ("destination_accounts.rs", include_str!("destination_accounts.rs")),
        ("destination_pages.rs", include_str!("destination_pages.rs")),
        ("destination_providers.rs", include_str!("destination_providers.rs")),
    ] {
        let code = code(source);
        for forbidden in ["destination_routes", ".routes", "FileTypeRoute", "DestinationInstance", "save_instance", "secrets::"] {
            assert!(!code.contains(forbidden), "{file} uses {forbidden}");
        }
    }
}

/// The routes screens are built only with the `routes-ui` feature.
#[test]
fn the_routes_window_is_behind_the_feature() {
    let lib = include_str!("lib.rs");
    let line = lib.lines().position(|l| l.trim() == "pub mod destination_routes;").expect("module declared");
    assert_eq!(lib.lines().nth(line - 1).map(str::trim), Some("#[cfg(feature = \"routes-ui\")]"));
    let task_settings = include_str!("task_settings.rs");
    let card = task_settings.find("fn upload_routes_card").unwrap();
    assert!(task_settings[..card].trim_end().ends_with("#[cfg(feature = \"routes-ui\")]"));
    let menus = include_str!("menus.rs");
    assert!(!menus.contains("destination_routes"), "the menus open the C# window");
}

#[test]
fn selecting_a_group_shows_its_first_page() {
    assert_eq!(super::first_page_of("image-uploaders"), "imgur");
    assert_eq!(super::first_page_of("url-shorteners"), "bitly");
    assert_eq!(super::first_page_of("dropbox"), "dropbox");
}

#[test]
fn close_cancels_all_in_flight_page_requests() {
    use std::sync::atomic::Ordering;

    let mut ui = super::DestinationUiState::default();
    for page in ["google-drive", "flickr", "mega", "lobfile", "pushbullet"] {
        ui.restart(page);
    }
    let flags: Vec<_> = ["google-drive", "flickr", "mega", "lobfile", "pushbullet"]
        .into_iter()
        .map(|p| (p, ui.cancel_flag(p)))
        .collect();
    for (p, flag) in &flags {
        assert!(!flag.load(Ordering::Relaxed), "{p} started cancelled");
    }

    ui.close();
    assert!(ui.closed());
    for (p, flag) in &flags {
        assert!(flag.load(Ordering::Relaxed), "{p} was not cancelled on close");
    }
}

#[test]
fn close_clears_transient_fields_and_pending_signins() {
    use crate::destination_accounts::Pending;
    use sharex_uploaders::oauth::OAuthInfo;

    let mut ui = super::DestinationUiState::default();
    ui.set_field("mega", "password", "typed-secret".into());
    ui.set_pending("flickr", Pending::OAuth1(OAuthInfo::default()));

    ui.close();
    assert!(ui.field("mega", "password").is_empty());
    assert!(ui.pending("flickr").is_none());
}

#[test]
fn direct_reads_reflect_config_mutations_immediately() {
    let mut config = sharex_uploaders::UploadersConfig { immich_url: "https://one.example".into(), ..Default::default() };
    let path = [pages::Step::Key("ImmichURL")];
    assert_eq!(pages::get_text(&config, &path), "https://one.example");

    config.immich_url = "https://two.example".into();
    assert_eq!(pages::get_text(&config, &path), "https://two.example");

    config.amazon_s3_settings.use_path_style = true;
    assert!(pages::get_bool(&config, &[pages::Step::Key("AmazonS3Settings"), pages::Step::Key("UsePathStyle")]));
}

#[test]
fn s3_dependent_row_enablement_and_close_cleanup() {
    let mut s3 = sharex_uploaders::config::AmazonS3Settings::default();
    assert!(!super::s3_custom_domain_enabled(&s3));
    assert!(!super::s3_multipart_concurrency_enabled(&s3));

    s3.use_custom_cname = true;
    s3.use_multipart_upload = true;
    assert!(super::s3_custom_domain_enabled(&s3));
    assert!(super::s3_multipart_concurrency_enabled(&s3));

    let mut ui = super::DestinationUiState::default();
    ui.s3_synced.insert("Bucket", "shots".into());
    ui.open_combo = Some("Endpoints");
    assert!(ui.s3_endpoint_selected("s3.eu-central-1.amazonaws.com").is_some());
    ui.close();
    assert!(ui.s3_synced.is_empty());
    assert!(ui.open_combo.is_none());
    assert!(ui.s3_endpoint_choice.is_none());
}

#[test]
fn s3_endpoint_choice_retains_selection_across_manual_endpoint_edits() {
    let mut ui = super::DestinationUiState::default();
    let frankfurt = sharex_uploaders::s3::S3_ENDPOINTS
        .iter()
        .position(|e| e.endpoint == "s3.eu-central-1.amazonaws.com")
        .unwrap();
    let wasabi = sharex_uploaders::s3::S3_ENDPOINTS
        .iter()
        .position(|e| e.name == "Wasabi")
        .unwrap();

    // Initialized once from the stored preset endpoint (`s3_endpoint_for`, case-insensitive).
    assert_eq!(ui.s3_endpoint_selected("S3.EU-CENTRAL-1.AMAZONAWS.COM"), Some(frankfurt));
    // Typing a custom endpoint keeps the initial preset selection rather than clearing the combo.
    assert_eq!(ui.s3_endpoint_selected("http://minio.example.com:9000"), Some(frankfurt));
    // Choosing another preset updates the retained selection.
    ui.set_s3_endpoint_selected(Some(wasabi));
    assert_eq!(ui.s3_endpoint_selected("custom.endpoint.example"), Some(wasabi));
    // Closing drops the cached choice so reopening starts fresh from the saved endpoint.
    ui.close();
    assert_eq!(ui.s3_endpoint_selected("custom.endpoint.example"), None);
}

#[test]
fn s3_escape_only_consumes_when_unblocked_and_open() {
    assert!(!super::should_close_combo_on_escape("escape", false, false));
    assert!(!super::should_close_combo_on_escape("escape", true, true));
    assert!(!super::should_close_combo_on_escape("enter", false, true));
    assert!(super::should_close_combo_on_escape("escape", false, true));
}

#[test]
fn imgur_albums_formatting_selection_and_oauth_guards() {
    use super::providers::{
        imgur_album_label, imgur_album_status_text, oauth_ready_for_request, reconcile_imgur_selected_album,
        selected_imgur_album_index,
    };
    use sharex_uploaders::config::ImgurAlbumData;
    use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};

    let titled = ImgurAlbumData { id: Some("id1".into()), title: Some("Vacation".into()), ..Default::default() };
    let blank_title = ImgurAlbumData { id: Some("id2".into()), title: Some("   ".into()), ..Default::default() };
    assert_eq!(imgur_album_label(&titled), "Vacation");
    assert_eq!(imgur_album_label(&blank_title), "id2");

    assert_eq!(imgur_album_status_text(0), tr(s::DestinationSettings_No_albums_loaded));
    assert_eq!(imgur_album_status_text(1), tr(s::DestinationSettings_Album_count_loaded_singular).replace("{0}", "1"));
    assert_eq!(imgur_album_status_text(3), tr(s::DestinationSettings_Album_count_loaded_plural).replace("{0}", "3"));

    let albums = vec![titled.clone(), blank_title.clone()];
    assert_eq!(selected_imgur_album_index(&albums, Some(&blank_title)), Some(1));
    assert_eq!(reconcile_imgur_selected_album(&albums, Some(&blank_title)), Some(blank_title));
    let missing = ImgurAlbumData { id: Some("gone".into()), title: Some("Gone".into()), ..Default::default() };
    assert_eq!(reconcile_imgur_selected_album(&albums, Some(&missing)), None);

    assert!(!oauth_ready_for_request(None));
    let mut info = OAuth2Info::new("client", "secret");
    info.token = Some(OAuth2Token { access_token: "$DPAPIEncrypted$abc".into(), refresh_token: "rt".into(), ..Default::default() });
    assert!(!oauth_ready_for_request(Some(&info)));
    info.token = Some(OAuth2Token { access_token: "at".into(), refresh_token: "rt".into(), ..Default::default() });
    assert!(oauth_ready_for_request(Some(&info)));
}

#[test]
fn onedrive_and_box_remote_folder_navigation_filter_and_guards() {
    use super::providers::{
        RemoteFolderItem, RemoteFolderState, RemoteProvider, box_folder_items_from_info, folder_count_status,
        onedrive_items_from_list, selected_remote_folder_text, write_selected_remote_folder,
    };
    use sharex_uploaders::box_storage::BoxFileInfo;
    use sharex_uploaders::config::{BoxFileEntry, OneDriveFileInfo, UploadersConfig};
    use sharex_uploaders::onedrive::OneDriveFileList;

    assert_eq!(folder_count_status(0), tr(s::DestinationSettings_No_child_folders));
    assert_eq!(folder_count_status(1), tr(s::DestinationSettings_Folder_count_singular).replace("{0}", "1"));
    assert_eq!(folder_count_status(2), tr(s::DestinationSettings_Folder_count_plural).replace("{0}", "2"));

    let od_list = OneDriveFileList {
        value: vec![
            OneDriveFileInfo { id: "od-1".into(), name: "Shots".into(), web_url: None },
            OneDriveFileInfo { id: "od-2".into(), name: "   ".into(), web_url: None },
        ],
    };
    let od_items = onedrive_items_from_list(&od_list);
    assert_eq!(od_items.len(), 2);
    assert_eq!(od_items[1].name, tr(s::DestinationSettings_Unnamed_folder));

    let box_info = BoxFileInfo {
        entries: vec![
            BoxFileEntry { entry_type: "file".into(), id: "f1".into(), name: "ignore.png".into(), ..Default::default() },
            BoxFileEntry { entry_type: "folder".into(), id: "d1".into(), name: "Work".into(), ..Default::default() },
            BoxFileEntry { entry_type: "folder".into(), id: "d2".into(), name: "".into(), ..Default::default() },
        ],
    };
    let box_items = box_folder_items_from_info(&box_info);
    assert_eq!(box_items.len(), 2);
    assert_eq!(box_items[0].id, "d1");
    assert_eq!(box_items[1].name, tr(s::DestinationSettings_Unnamed_folder));

    let mut state = RemoteFolderState::new(RemoteProvider::Box);
    assert_eq!(state.current().id, "0");
    assert!(!state.can_go_back());
    state.apply_children(box_items);
    assert_eq!(state.status, folder_count_status(2));

    state.list_selected = Some(0);
    let opened = state.prepare_open_selected().expect("selected folder opens");
    assert_eq!(opened.id, "d1");
    assert!(state.can_go_back());

    let back = state.prepare_back().expect("back pops stack");
    assert_eq!(back.id, "0");
    assert!(!state.can_go_back());

    let mut cfg = UploadersConfig::default();
    assert_eq!(selected_remote_folder_text(RemoteProvider::OneDrive, &cfg), tr(s::OneDrive_Root_folder));
    write_selected_remote_folder(RemoteProvider::Box, &mut cfg, &RemoteFolderItem { id: "d1".into(), name: "Work".into() });
    assert_eq!(cfg.box_selected_folder.id, "d1");
    assert_eq!(selected_remote_folder_text(RemoteProvider::Box, &cfg), "Work");

    let reset_root = state.prepare_root(RemoteProvider::Box);
    write_selected_remote_folder(RemoteProvider::Box, &mut cfg, &reset_root);
    assert_eq!(cfg.box_selected_folder.id, "0");
    assert_eq!(selected_remote_folder_text(RemoteProvider::Box, &cfg), "Root folder");
    cfg.box_selected_folder.name = "   ".into();
    assert_eq!(selected_remote_folder_text(RemoteProvider::Box, &cfg), "Root folder");

    state.apply_not_connected();
    assert_eq!(state.status, tr(s::DestinationSettings_Not_connected));
}

#[test]
fn mega_lazy_tree_expand_retry_selection_and_cleanup() {
    use super::providers::{MegaTreeState, MegaVisibleRow, mega_is_selected, mega_ready_for_request};
    use sharex_uploaders::config::{MegaFolderInfo, UploadersConfig};

    let mut cfg = UploadersConfig::default();
    assert!(!mega_ready_for_request(&cfg));
    cfg.mega_session_id = "$DPAPIEncrypted$xyz".into();
    cfg.mega_master_key = "key".into();
    assert!(!mega_ready_for_request(&cfg));
    cfg.mega_session_id = "sid".into();
    assert!(mega_ready_for_request(&cfg));

    let mut tree = MegaTreeState::default();
    // Initial root is collapsed with root selected when `MegaSelectedFolder.id` is empty.
    assert!(mega_is_selected(&tree.node(0).unwrap().folder, &cfg.mega_selected_folder));
    assert_eq!(tree.visible_rows().len(), 1);

    // Expanding while disconnected leaves `loaded = false` with `"…"` placeholder and triggers no fetch.
    assert!(tree.begin_expand(0, false).is_none());
    let rows = tree.visible_rows();
    assert_eq!(rows.len(), 2);
    assert!(matches!(rows[1], MegaVisibleRow::Placeholder { parent_id: 0, label: "\u{2026}", .. }));
    tree.collapse(0);

    // Expanding while connected starts fetch; error restores placeholder so collapse+expand retries cleanly.
    assert!(tree.begin_expand(0, true).is_some());
    tree.apply_error(0);
    assert!(!tree.node(0).unwrap().loaded);
    tree.collapse(0);

    assert!(tree.begin_expand(0, true).is_some());
    tree.apply_loaded(
        0,
        vec![
            MegaFolderInfo { id: "m1".into(), name: "Alpha".into() },
            MegaFolderInfo { id: "m2".into(), name: "Beta".into() },
        ],
    );
    let loaded_rows = tree.visible_rows();
    assert_eq!(loaded_rows.len(), 3);
    assert_eq!(loaded_rows[1].label(), "Alpha");
    assert_eq!(loaded_rows[2].label(), "Beta");

    // Selecting child node updates `MegaSelectedFolder`.
    let child_folder = tree.node(1).unwrap().folder.clone();
    cfg.mega_selected_folder = child_folder.clone();
    assert!(mega_is_selected(&child_folder, &cfg.mega_selected_folder));
    assert!(!mega_is_selected(&tree.node(0).unwrap().folder, &cfg.mega_selected_folder));

    // Verify `forget("mega")` and `close()` reset transient states and cancel active requests.
    let mut ui = super::DestinationUiState::default();
    let g_imgur = ui.restart("imgur-albums");
    let g_od = ui.restart("onedrive-folders");
    let g_mega = ui.restart("mega-folders");
    ui.imgur_status = Some("1 album loaded".into());
    ui.open_combo = Some("ImgurAlbum");
    ui.remote_folders.insert("onedrive", super::providers::RemoteFolderState::new(super::providers::RemoteProvider::OneDrive));
    ui.mega_tree = tree;

    let imgur_cancel = ui.cancel_flag("imgur-albums");
    let od_cancel = ui.cancel_flag("onedrive-folders");
    let mega_cancel = ui.cancel_flag("mega-folders");
    assert!(ui.is_current("imgur-albums", g_imgur));
    assert!(ui.is_current("onedrive-folders", g_od));
    assert!(ui.is_current("mega-folders", g_mega));

    ui.forget("mega");
    assert!(mega_cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!ui.is_current("mega-folders", g_mega));
    assert_eq!(ui.mega_tree.nodes.len(), 1);

    ui.close();
    assert!(imgur_cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert!(od_cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert!(ui.open_combo.is_none());
    assert!(ui.imgur_status.is_none());
    assert!(ui.remote_folders.is_empty());
    assert_eq!(ui.mega_tree.nodes.len(), 1);
}

#[test]
fn persist_refreshed_oauth_handles_rotation_disconnect_relogin_and_concurrent_edits() {
    use super::providers::persist_refreshed_oauth;
    use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};

    let initial = Some(OAuth2Token {
        access_token: "at-1".into(),
        refresh_token: "rt-1".into(),
        ..Default::default()
    });
    let rotated = Some(OAuth2Token {
        access_token: "at-2".into(),
        refresh_token: "rt-2".into(),
        ..Default::default()
    });

    // 1. Token rotated + downstream error -> rotated token persisted when account is still at initial token.
    let mut stored = Some(OAuth2Info { token: initial.clone(), ..OAuth2Info::new("cid", "csec") });
    assert!(persist_refreshed_oauth(&mut stored, &initial, rotated.clone()));
    assert_eq!(stored.as_ref().and_then(|i| i.token.as_ref()), rotated.as_ref());

    // 2. Token unchanged -> returns false and leaves stored untouched.
    let mut unchanged = Some(OAuth2Info { token: initial.clone(), ..OAuth2Info::new("cid", "csec") });
    assert!(!persist_refreshed_oauth(&mut unchanged, &initial, initial.clone()));
    assert_eq!(unchanged.as_ref().and_then(|i| i.token.as_ref()), initial.as_ref());

    // 3. Disconnected while request was in flight (an account without a token, or none) -> does not resurrect.
    let mut disconnected = Some(OAuth2Info::new("cid", "csec"));
    assert!(!persist_refreshed_oauth(&mut disconnected, &initial, rotated.clone()));
    assert!(disconnected.as_ref().unwrap().token.is_none());
    let mut none_stored = None;
    assert!(!persist_refreshed_oauth(&mut none_stored, &initial, rotated.clone()));
    assert!(none_stored.is_none());

    // 4. Re-logged in with a new token while request was in flight -> does not clobber the new login.
    let newer_login = Some(OAuth2Token {
        access_token: "at-new".into(),
        refresh_token: "rt-new".into(),
        ..Default::default()
    });
    let mut relogged = Some(OAuth2Info { token: newer_login.clone(), ..OAuth2Info::new("cid", "csec") });
    assert!(!persist_refreshed_oauth(&mut relogged, &initial, rotated.clone()));
    assert_eq!(relogged.as_ref().and_then(|i| i.token.as_ref()), newer_login.as_ref());

    // 5. Concurrent client_id / client_secret edit preserved when only token is updated.
    let mut edited = Some(OAuth2Info { token: initial.clone(), ..OAuth2Info::new("new-cid", "new-csec") });
    assert!(persist_refreshed_oauth(&mut edited, &initial, rotated.clone()));
    let updated = edited.unwrap();
    assert_eq!(updated.client_id, "new-cid");
    assert_eq!(updated.client_secret, "new-csec");
    assert_eq!(updated.token, rotated);
}

#[test]
fn reset_provider_state_clears_transient_ui_and_cancels_inflight_requests() {
    use super::providers::{MegaTreeState, RemoteFolderState, RemoteProvider};
    use sharex_uploaders::config::MegaFolderInfo;
    use std::sync::atomic::Ordering;

    let mut ui = super::DestinationUiState::default();

    let g_imgur = ui.restart("imgur-albums");
    let c_imgur = ui.cancel_flag("imgur-albums");
    ui.imgur_status = Some("2 albums loaded".into());
    ui.open_combo = Some("ImgurAlbum");

    let g_od = ui.restart("onedrive-folders");
    let c_od = ui.cancel_flag("onedrive-folders");
    ui.remote_folders.insert("onedrive", RemoteFolderState::new(RemoteProvider::OneDrive));

    let g_box = ui.restart("box-folders");
    let c_box = ui.cancel_flag("box-folders");
    ui.remote_folders.insert("box", RemoteFolderState::new(RemoteProvider::Box));

    let g_mega = ui.restart("mega-folders");
    let c_mega = ui.cancel_flag("mega-folders");
    let mut tree = MegaTreeState::default();
    tree.apply_loaded(0, vec![MegaFolderInfo { id: "m1".into(), name: "Folder".into() }]);
    ui.mega_tree = tree;

    ui.reset_provider_state("imgur");
    assert!(c_imgur.load(Ordering::Relaxed));
    assert!(!ui.is_current("imgur-albums", g_imgur));
    assert!(ui.imgur_status.is_none());
    assert!(ui.open_combo.is_none());

    ui.reset_provider_state("onedrive");
    assert!(c_od.load(Ordering::Relaxed));
    assert!(!ui.is_current("onedrive-folders", g_od));
    assert!(!ui.remote_folders.contains_key("onedrive"));
    assert!(ui.remote_folders.contains_key("box"));

    ui.reset_provider_state("box");
    assert!(c_box.load(Ordering::Relaxed));
    assert!(!ui.is_current("box-folders", g_box));
    assert!(!ui.remote_folders.contains_key("box"));

    ui.reset_provider_state("mega");
    assert!(c_mega.load(Ordering::Relaxed));
    assert!(!ui.is_current("mega-folders", g_mega));
    assert_eq!(ui.mega_tree.nodes.len(), 1);
}
