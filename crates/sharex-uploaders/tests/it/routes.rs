use sharex_uploaders::UploadData;
use sharex_core::settings::UploaderFilter;
use sharex_uploaders::config::UploadersConfig;
use sharex_uploaders::custom::{CustomUploaderDestinationType, CustomUploaderItem};
use sharex_uploaders::routes::{
    FileTypeRoute, FileTypeRouteTable, RouteOutcome, RouteSource, RouteStore, RouteTarget, can_take_extension,
    describe_with_category, normalize_extension, resolve_upload_route, upload_with_routes,
};
use sharex_uploaders::{DataKind, Destinations, Job, NoInteraction, UploaderService};
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

fn default_dests() -> Destinations {
    Destinations {
        image: "Imgur".into(),
        image_file: "Dropbox".into(),
        text: "Hastebin".into(),
        text_file: "Dropbox".into(),
        file: "AmazonS3".into(),
        url_shortener: "Isgd".into(),
    }
}

fn serve_once(body: &'static str) -> (String, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(String::new()));
    let rec = recorded.clone();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let mut content_length = None;
        let mut header_end = None;
        loop {
            let n = stream.read(&mut tmp).unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if header_end.is_none()
                && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let head = String::from_utf8_lossy(&buf[..pos]);
                for line in head.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_length = v.trim().parse::<usize>().ok();
                    }
                }
            }
            if let Some(end) = header_end
                && buf.len() >= end + content_length.unwrap_or(0)
            {
                break;
            }
        }
        *rec.lock().unwrap() = String::from_utf8_lossy(&buf).into_owned();
        let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        let _ = stream.write_all(reply.as_bytes());
    });
    (format!("http://{addr}"), recorded)
}

#[test]
fn route_wins_over_every_category_and_longest_extension_wins() {
    let mut cfg = UploadersConfig::default();
    cfg.custom_uploaders_list.push(CustomUploaderItem {
        name: "Docs Host".into(),
        destination_type: CustomUploaderDestinationType::FileUploader,
        request_url: "https://docs.example/upload".into(),
        ..Default::default()
    });
    let dests = default_dests();
    let docs = RouteTarget::resolve("Docs Host", &cfg).unwrap();
    let s3 = RouteTarget::resolve("AmazonS3", &cfg).unwrap();
    let b2 = RouteTarget::resolve("Backblaze B2", &cfg).unwrap();

    let mut table = FileTypeRouteTable::default();
    assert_eq!(table.set(".MD", &docs).unwrap(), "md");
    assert_eq!(table.set("gz", &s3).unwrap(), "gz");
    assert_eq!(table.set("tar.gz", &b2).unwrap(), "tar.gz");

    // Category-independent: .md goes to Docs Host whether uploaded as Text, File, or Image.
    for kind in [DataKind::Text, DataKind::File, DataKind::Image] {
        let out = resolve_upload_route(&cfg, &dests, &table, &[], None, kind, "/tmp/NOTES.MD");
        let RouteOutcome::Resolved(r) = out else { panic!("expected resolved") };
        assert_eq!(r.target, docs);
        assert_eq!(r.source, RouteSource::FileTypeRoute { extension: "md".into() });
    }

    // Bare name "md" or ".md" does not match extension "md".
    assert!(table.find_route("md").is_none());
    assert!(table.find_route(".md").is_none());
    assert!(table.find_route("notes.markdown").is_none());

    // Longest extension wins: backup.tar.gz -> Backblaze B2, log.gz -> Amazon S3.
    let RouteOutcome::Resolved(tgz) = resolve_upload_route(&cfg, &dests, &table, &[], None, DataKind::File, "backup.tar.gz") else {
        panic!("expected resolved")
    };
    assert_eq!(tgz.target, b2);
    let RouteOutcome::Resolved(gz) = resolve_upload_route(&cfg, &dests, &table, &[], None, DataKind::File, "log.gz") else {
        panic!("expected resolved")
    };
    assert_eq!(gz.target, s3);

    // Explicit per-upload override beats the route table.
    let dropbox = RouteTarget::resolve("Dropbox", &cfg).unwrap();
    let RouteOutcome::Resolved(exp) =
        resolve_upload_route(&cfg, &dests, &table, &[], Some(&dropbox), DataKind::File, "/tmp/notes.md")
    else {
        panic!("expected resolved")
    };
    assert_eq!(exp.target, dropbox);
    assert_eq!(exp.source, RouteSource::ExplicitOverride);

    // File type route beats legacy UploaderFilters.
    let filters = vec![UploaderFilter { uploader: "Dropbox".into(), extensions: vec!["md".into()], ..Default::default() }];
    let RouteOutcome::Resolved(over_filter) =
        resolve_upload_route(&cfg, &dests, &table, &filters, None, DataKind::File, "readme.md")
    else {
        panic!("expected resolved")
    };
    assert_eq!(over_filter.target, docs);
}

#[test]
fn compatibility_validation_bad_extensions_and_labels() {
    let cfg = UploadersConfig::default();
    let imgur = RouteTarget::resolve("Imgur", &cfg).unwrap();
    let gist = RouteTarget::resolve("Gist", &cfg).unwrap();
    let s3 = RouteTarget::resolve("AmazonS3", &cfg).unwrap();

    // Image uploader: images OK, Imgur video OK, markdown rejected.
    assert!(can_take_extension(&imgur, "PNG").is_ok());
    assert!(can_take_extension(&imgur, "webp").is_ok());
    assert!(can_take_extension(&imgur, "mp4").is_ok());
    assert!(can_take_extension(&imgur, "md").unwrap_err().contains("cannot take"));

    // Text uploader: md/json/rs OK, png rejected.
    assert!(can_take_extension(&gist, "md").is_ok());
    assert!(can_take_extension(&gist, "json").is_ok());
    assert!(can_take_extension(&gist, "rs").is_ok());
    assert!(can_take_extension(&gist, "png").unwrap_err().contains("cannot take"));

    // File uploader: everything OK including multi-part and exotic extensions.
    assert!(can_take_extension(&s3, "md").is_ok());
    assert!(can_take_extension(&s3, "tar.gz").is_ok());
    assert!(can_take_extension(&s3, "iso").is_ok());

    // Bad extensions rejected.
    for bad in ["", ".", "a/b", "a\\b", "*.md", "md.", "foo bar", "a..b"] {
        assert_eq!(normalize_extension(bad), None, "expected None for {bad:?}");
    }

    // Category labels never duplicate "(Category)".
    assert_eq!(describe_with_category("Docs (File)", "File"), "Docs (File)");
    assert_eq!(describe_with_category("Docs (file)", "File"), "Docs (file)");
    assert_eq!(describe_with_category("Amazon S3", "File"), "Amazon S3 (File)");
}

#[test]
fn renaming_preserves_multi_part_override_extension() {
    let cfg = UploadersConfig::default();
    let s3 = RouteTarget::resolve("AmazonS3", &cfg).unwrap();
    let mut table = FileTypeRouteTable::default();
    assert_eq!(table.extension_to_keep("/tmp/archive.my.bak"), "bak");

    table.set("my.bak", &s3).unwrap();
    assert_eq!(table.extension_to_keep("/tmp/archive.MY.BAK"), "MY.BAK");
    assert_eq!(table.extension_to_keep("/tmp/backup.TAR.GZ"), "TAR.GZ");
    assert_eq!(table.extension_to_keep("notes.md"), "md");
}

#[test]
fn broken_route_stops_instead_of_silently_redirecting() {
    let cfg = UploadersConfig::default();
    let dests = default_dests();
    let table = FileTypeRouteTable {
        file_type_overrides: vec![FileTypeRoute { extension: "md".into(), target: "custom:Removed Docs".into() }],
        ..Default::default()
    };
    let outcome = resolve_upload_route(&cfg, &dests, &table, &[], None, DataKind::File, "readme.md");
    assert_eq!(
        outcome,
        RouteOutcome::BrokenRoute { extension: "md".into(), missing_target: "custom:Removed Docs".into() }
    );

    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let res = upload_with_routes(
        &Job::default(),
        &cfg,
        &dests,
        &table,
        &[],
        None,
        DataKind::File,
        UploadData::from(b"# doc".to_vec()),
        "readme.md",
        &interaction,
    );
    assert!(!res.is_success && res.is_error());
    assert!(res.errors_text().contains("Removed Docs"), "{}", res.errors_text());
}

#[test]
fn end_to_end_custom_uploader_route_and_cross_process_sync() {
    let (server_url, recorded) = serve_once("https://docs.example/uploaded/readme.md");
    let mut cfg = UploadersConfig::default();
    cfg.custom_uploaders_list.push(CustomUploaderItem {
        name: "KovaForge Docs".into(),
        destination_type: CustomUploaderDestinationType::FileUploader,
        request_url: format!("{server_url}/docs"),
        body: sharex_uploaders::custom::CustomUploaderBody::Binary,
        ..Default::default()
    });
    let dests = default_dests();

    // Cross-process sync test using two RouteStore instances pointing at the same file.
    let dir = std::env::temp_dir().join(format!("sharex-routes-test-{}", sharex_uploaders::crypto::random_alphanumeric(10)));
    let path = dir.join("FileTypeRoutes.json");

    let app_store = RouteStore::load(&path, false);
    let cli_store = RouteStore::load(&path, false);

    // CLI adds `.md -> custom:KovaForge Docs`
    let docs_target = RouteTarget::resolve("KovaForge Docs", &cfg).unwrap();
    assert_eq!(cli_store.set_route(".MD", &docs_target).unwrap(), "md");
    // Bump mtime forward slightly so fast filesystems always register a distinct timestamp.
    let f = std::fs::File::options().write(true).open(&path).unwrap();
    f.set_times(std::fs::FileTimes::new().set_modified(SystemTime::now() + Duration::from_secs(2))).unwrap();

    // Running app sees the CLI's new route without restart!
    let app_table = app_store.snapshot();
    assert_eq!(app_table.file_type_overrides.len(), 1);
    assert_eq!(app_table.file_type_overrides[0].extension, "md");

    // App adds another route `.pdf -> AmazonS3`; CLI's `.md` route survives!
    let s3_target = RouteTarget::BuiltIn(UploaderService::File("AmazonS3"));
    assert_eq!(app_store.set_route("pdf", &s3_target).unwrap(), "pdf");
    let reloaded = RouteStore::load(&path, false).snapshot();
    assert_eq!(reloaded.file_type_overrides.len(), 2);
    assert_eq!(reloaded.file_type_overrides[0].extension, "md");
    assert_eq!(reloaded.file_type_overrides[1].extension, "pdf");

    // Upload a `.md` file as DataKind::Text AND verify it routes to the File custom uploader (KovaForge Docs)!
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let res = upload_with_routes(
        &Job::default(),
        &cfg,
        &dests,
        &reloaded,
        &[],
        None,
        DataKind::Text,
        UploadData::from(b"# Hello Docs".to_vec()),
        "readme.md",
        &interaction,
    );
    assert!(res.is_success, "errors: {:?}", res.errors);
    assert_eq!(res.url, "https://docs.example/uploaded/readme.md");
    let req = recorded.lock().unwrap();
    assert!(req.starts_with("POST /docs HTTP/1.1"), "{req}");
    assert!(req.contains("# Hello Docs"), "{req}");

    // Removing the route works cleanly and returns false on second remove.
    assert!(cli_store.remove_route(".md").unwrap());
    assert!(!cli_store.remove_route("md").unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name the settings of the C# ShareX can hold, of a service that is gone, must not send files somewhere else.
#[test]
fn an_unknown_destination_is_refused() {
    let cfg = UploadersConfig::default();
    let dests = Destinations { image: "Photobucket".into(), ..default_dests() };
    let outcome = resolve_upload_route(&cfg, &dests, &FileTypeRouteTable::default(), &[], None, DataKind::Image, "a.png");
    assert_eq!(outcome, RouteOutcome::BrokenRoute { extension: "Image".into(), missing_target: "Photobucket".into() });
}

/// A route file that does not read is never lost: what is damaged is kept, and a byte order mark is not damage.
#[test]
fn a_damaged_route_file_is_kept() {
    let dir = std::env::temp_dir().join(format!("sharex-routes-damaged-{}", sharex_uploaders::crypto::random_alphanumeric(10)));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("FileTypeRoutes.json");
    let bad = dir.join("FileTypeRoutes.json.bad");
    let gist = RouteTarget::BuiltIn(UploaderService::Text("Gist"));

    // Not UTF-8, at the start.
    std::fs::write(&path, b"\xff\xfe{\0").unwrap();
    let store = RouteStore::load(&path, false);
    store.set_route("md", &gist).unwrap();
    assert_eq!(std::fs::read(&bad).unwrap(), b"\xff\xfe{\0");

    // A typo made by hand while the app runs. The routes the app has go on.
    std::fs::remove_file(&bad).unwrap();
    std::fs::write(&path, "{ typo").unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(SystemTime::now() + Duration::from_secs(5)).unwrap();
    store.set_route("txt", &gist).unwrap();
    assert_eq!(std::fs::read(&bad).unwrap(), b"{ typo");
    let saved = std::fs::read_to_string(&path).unwrap();
    assert_eq!(serde_json::from_str::<FileTypeRouteTable>(&saved).unwrap().file_type_overrides.len(), 2);

    std::fs::remove_file(&bad).unwrap();
    std::fs::write(&path, format!("\u{feff}{saved}")).unwrap();
    assert_eq!(RouteStore::load(&path, false).snapshot().file_type_overrides.len(), 2);
    assert!(!bad.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An extension's own route counts as a use of the instance it goes to.
#[test]
fn an_instance_an_extension_uses_is_not_removed_without_a_replacement() {
    let mut table = FileTypeRouteTable::default();
    let add = |table: &mut FileTypeRouteTable, name: &str, uploader: &str| table.add_instance(name, uploader, serde_json::json!({}), None).unwrap();
    let first = add(&mut table, "First", "Dropbox");
    let second = add(&mut table, "Second", "Dropbox");
    let images = add(&mut table, "Pictures", "Imgur");
    let target = RouteTarget::Instance { id: first.id.clone(), name: first.name.clone(), uploader: first.uploader.clone() };
    table.set("md", &target).unwrap();

    let refused = table.remove_instance(&first.id, None, None).unwrap_err();
    assert!(refused.contains(".md"), "{refused}");
    assert!(table.remove_instance(&first.id, Some(&images.id), None).is_err(), "Imgur takes no .md files");
    table.remove_instance(&first.id, Some(&second.id), None).unwrap();
    assert_eq!(table.file_type_overrides[0].target, format!("instance:{}", second.id));
}
