//! Uploads to a local server with a custom uploader and checks the request and the parsed result.

use sharex_uploaders::UploadData;
use sharex_uploaders::custom::{CustomUploaderBody, CustomUploaderDestinationType};
use sharex_uploaders::{CustomUploaderItem, DataKind, Destinations, Interaction, Job, NoInteraction, UploadersConfig};
use indexmap::IndexMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// Serves one request and returns what it received.
fn serve_once(response_body: &'static str) -> (String, Arc<Mutex<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let received = Arc::new(Mutex::new(Vec::new()));
    let store = received.clone();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = Vec::new();
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
            head.extend_from_slice(line.as_bytes());
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        head.extend(body);
        *store.lock().unwrap() = head;
        let mut stream = stream;
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}", response_body.len()).unwrap();
    });
    (address, received)
}

#[test]
fn custom_image_upload() {
    let (address, received) = serve_once(r#"{"data":{"link":"https://i.example/abc.png","delete":"https://example/del/abc"}}"#);
    let mut config = UploadersConfig::default();
    config.custom_uploaders_list.push(CustomUploaderItem {
        version: "18.0.0".into(),
        name: "Local".into(),
        destination_type: CustomUploaderDestinationType::ImageUploader,
        request_url: format!("{address}/upload"),
        parameters: Some(IndexMap::from([("key".to_string(), "k 1".to_string())])),
        headers: Some(IndexMap::from([("Authorization".to_string(), "Bearer {base64:a:b}".to_string())])),
        body: CustomUploaderBody::MultipartFormData,
        arguments: Some(IndexMap::from([("title".to_string(), "{filename}".to_string())])),
        file_form_name: "file".into(),
        url: "{json:data.link}".into(),
        deletion_url: "{json:data.delete}".into(),
        ..Default::default()
    });
    let destinations = Destinations {
        image: "CustomImageUploader".into(),
        image_file: String::new(),
        text: String::new(),
        text_file: String::new(),
        file: String::new(),
        url_shortener: String::new(),
    };
    let progress = Arc::new(Mutex::new(0u64));
    let p = progress.clone();
    let job = Job { progress: Some(Arc::new(move |pr| *p.lock().unwrap() = pr.position)), ..Default::default() };
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let data: Arc<[u8]> = Arc::from(vec![7u8; 5000]);
    let result = sharex_uploaders::upload(&job, &config, &destinations, DataKind::Image, UploadData::from(data), "shot 1.png", &interaction);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.url, "https://i.example/abc.png");
    assert_eq!(result.deletion_url, "https://example/del/abc");
    assert_eq!(*progress.lock().unwrap(), 5000);
    let request = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
    assert!(request.starts_with("POST /upload?key=k+1 HTTP/1.1"), "{request}");
    assert!(request.contains("authorization: Bearer YTpi") || request.contains("Authorization: Bearer YTpi"));
    assert!(request.contains("name=\"title\"\r\n\r\nshot 1.png\r\n"));
    assert!(request.contains("name=\"file\"; filename=\"shot 1.png\"\r\nContent-Type: image/png"));
}

/// Destinations with only the image and text uploaders set.
fn custom_destination(image: &str, text: &str) -> Destinations {
    Destinations { image: image.into(), image_file: String::new(), text: text.into(), text_file: String::new(), file: String::new(), url_shortener: String::new() }
}

/// `CustomTextUploader.UploadTextCoreAsync`: a form data body with no file form name sends the arguments alone, the
/// text where `{input}` is.
#[test]
fn custom_text_upload_with_form_data_and_no_file_form_name() {
    let (address, received) = serve_once(r#"{"id":"abc"}"#);
    let mut config = UploadersConfig::default();
    config.custom_uploaders_list.push(CustomUploaderItem {
        version: "18.0.0".into(),
        name: "Paste".into(),
        destination_type: CustomUploaderDestinationType::TextUploader,
        request_url: format!("{address}/create"),
        body: CustomUploaderBody::MultipartFormData,
        arguments: Some(IndexMap::from([("content".to_string(), "{input}".to_string()), ("title".to_string(), "{filename}".to_string())])),
        url: "https://paste.example/{json:id}".into(),
        ..Default::default()
    });
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::upload(&Job::default(), &config, &custom_destination("", "CustomTextUploader"), DataKind::Text, UploadData::from(b"hello paste".to_vec()), "note.txt", &interaction);
    assert!(result.errors.is_empty());
    assert_eq!(result.url, "https://paste.example/abc");
    let request = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
    assert!(request.starts_with("POST /create HTTP/1.1"), "{request}");
    assert!(request.contains("name=\"content\"\r\n\r\nhello paste\r\n"), "{request}");
    assert!(request.contains("name=\"title\"\r\n\r\nnote.txt\r\n"), "{request}");
    assert!(!request.contains("filename="), "{request}");
}

/// With a file form name the text is sent as the form's file.
#[test]
fn custom_text_upload_with_form_data_and_a_file_form_name() {
    let (address, received) = serve_once(r#"{"id":"abc"}"#);
    let mut config = UploadersConfig::default();
    config.custom_uploaders_list.push(CustomUploaderItem {
        version: "18.0.0".into(),
        name: "Paste".into(),
        destination_type: CustomUploaderDestinationType::TextUploader,
        request_url: format!("{address}/create"),
        body: CustomUploaderBody::MultipartFormData,
        file_form_name: "file".into(),
        url: "https://paste.example/{json:id}".into(),
        ..Default::default()
    });
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::upload(&Job::default(), &config, &custom_destination("", "CustomTextUploader"), DataKind::Text, UploadData::from(b"hello paste".to_vec()), "note.txt", &interaction);
    assert!(result.errors.is_empty());
    assert_eq!(result.url, "https://paste.example/abc");
    let request = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
    assert!(request.contains("name=\"file\"; filename=\"note.txt\""), "{request}");
    assert!(request.contains("\r\n\r\nhello paste\r\n"), "{request}");
}

/// A binary body sends the text itself: it has no file form name to ask for.
#[test]
fn custom_text_upload_with_a_binary_body() {
    let (address, received) = serve_once(r#"{"id":"abc"}"#);
    let mut config = UploadersConfig::default();
    config.custom_uploaders_list.push(CustomUploaderItem {
        version: "18.0.0".into(),
        name: "Paste".into(),
        destination_type: CustomUploaderDestinationType::TextUploader,
        request_url: format!("{address}/create"),
        body: CustomUploaderBody::Binary,
        url: "https://paste.example/{json:id}".into(),
        ..Default::default()
    });
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::upload(&Job::default(), &config, &custom_destination("", "CustomTextUploader"), DataKind::Text, UploadData::from(b"hello paste".to_vec()), "note.txt", &interaction);
    assert!(result.errors.is_empty());
    assert_eq!(result.url, "https://paste.example/abc");
    let request = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
    assert!(request.ends_with("\r\n\r\nhello paste"), "{request}");
}

/// The image uploader has a file to send, so it still asks for the file form name (`GetFileFormName`).
#[test]
fn custom_image_upload_with_form_data_and_no_file_form_name_is_refused() {
    let mut config = UploadersConfig::default();
    config.custom_uploaders_list.push(CustomUploaderItem {
        version: "18.0.0".into(),
        name: "Local".into(),
        destination_type: CustomUploaderDestinationType::ImageUploader,
        request_url: "http://127.0.0.1:9/upload".into(),
        body: CustomUploaderBody::MultipartFormData,
        ..Default::default()
    });
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::upload(&Job::default(), &config, &custom_destination("CustomImageUploader", ""), DataKind::Image, UploadData::from(vec![7u8; 16]), "shot.png", &interaction);
    assert_eq!(result.errors, ["\"File form name\" must be configured."]);
}

#[test]
fn missing_custom_uploader() {
    let config = UploadersConfig::default();
    let destinations = Destinations {
        image: "CustomImageUploader".into(),
        image_file: String::new(),
        text: String::new(),
        text_file: String::new(),
        file: String::new(),
        url_shortener: String::new(),
    };
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::upload(&Job::default(), &config, &destinations, DataKind::Image, UploadData::from(vec![1u8]), "a.png", &interaction);
    assert!(result.is_error());
    assert!(result.errors_text().contains("Destination settings"));
    // The "{0} error" title (`UploaderErrorInfo.Title`) is kept beside the errors, so the error text the Error and
    // Response windows show is `ErrorsToString`: the texts only.
    assert!(result.error_title.ends_with(" error"), "{:?}", result.error_title);
    assert!(!result.errors.contains(&result.error_title));
    assert!(!result.errors_text().starts_with(&result.error_title));
}

#[test]
fn null_text_fields_read_as_empty() {
    let json = r#"{"Name":"x","RequestURL":"https://example.com","URL":"{json:url}","ThumbnailURL":null,"DeletionURL":null}"#;
    let item: sharex_uploaders::CustomUploaderItem = serde_json::from_str(json).unwrap();
    assert_eq!(item.url, "{json:url}");
    assert_eq!(item.thumbnail_url, "");
    assert_eq!(item.deletion_url, "");
}

#[test]
fn uploader_filter_overrides_default_destination() {
    let (address, received) = serve_once(r#"{"success":true,"files":[{"url":"https://pomf.example/clip.mp4"}]}"#);
    let mut config = UploadersConfig::default();
    config.pomf_uploader.upload_url = Some(format!("{address}/pomf"));

    // Default image destination is Imgur (unconfigured); filter routes `.webp` to Pomf (file uploader).
    let destinations = Destinations {
        image: "Imgur".into(),
        image_file: "Dropbox".into(),
        text: "Hastebin".into(),
        text_file: "Dropbox".into(),
        file: "Dropbox".into(),
        url_shortener: String::new(),
    };
    let filters = vec![
        sharex_core::settings::UploaderFilter::new("pomf", [".webp", "tar.gz"]),
        sharex_core::settings::UploaderFilter::new("CustomFileUploader", ["webp"]),
    ];

    assert_eq!(
        sharex_uploaders::match_filter(&filters, "shot.WEBP"),
        Some(sharex_uploaders::UploaderService::File("Pomf"))
    );
    assert_eq!(sharex_uploaders::match_filter(&filters, "shot.png"), None);

    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::upload_with_filters(
        &Job::default(),
        &config,
        &destinations,
        &filters,
        DataKind::Image,
        UploadData::from(b"webp-bytes".to_vec()),
        "shot.webp",
        &interaction,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.url, "https://pomf.example/clip.mp4");
    let request = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
    assert!(request.starts_with("POST /pomf HTTP/1.1"), "{request}");
}

#[test]
fn uploader_filter_unknown_service_falls_back_to_default() {
    // Matches WorkerTask.CheckUploadFilters: FirstOrDefault finds the first matching extension; if
    // its Uploader is unknown, it falls back to the normal destination instead of checking later filters.
    let filters = vec![
        sharex_core::settings::UploaderFilter::new("NoSuchService", ["png"]),
        sharex_core::settings::UploaderFilter::new("Pomf", ["png"]),
    ];
    assert_eq!(sharex_uploaders::match_filter(&filters, "shot.png"), None);
    // "FileUploader" is a category sentinel, not a concrete generic uploader service.
    let sentinel = vec![sharex_core::settings::UploaderFilter::new("FileUploader", ["png"])];
    assert_eq!(sharex_uploaders::match_filter(&sentinel, "shot.png"), None);
    // Case-insensitive resolution works for image, text and file services.
    assert_eq!(
        sharex_uploaders::UploaderService::from_identifier("imgur"),
        Some(sharex_uploaders::UploaderService::Image("Imgur"))
    );
    assert_eq!(
        sharex_uploaders::UploaderService::from_identifier("hastebin"),
        Some(sharex_uploaders::UploaderService::Text("Hastebin"))
    );
    assert_eq!(
        sharex_uploaders::UploaderService::from_identifier("amazons3"),
        Some(sharex_uploaders::UploaderService::File("AmazonS3"))
    );
    assert!(!sharex_uploaders::UploaderService::all().is_empty());
}

#[test]
fn simple_url_sharing_services_format_urls() {
    let url = "https://example.com/a b?x=1&y=2";
    let enc = "https%3A%2F%2Fexample.com%2Fa%20b%3Fx%3D1%26y%3D2";
    let cases = [
        ("Facebook", format!("https://www.facebook.com/sharer/sharer.php?u={enc}")),
        ("Reddit", format!("http://www.reddit.com/submit?url={enc}")),
        ("Pinterest", format!("http://pinterest.com/pin/create/button/?url={enc}&media={enc}")),
        ("Tumblr", format!("https://www.tumblr.com/share?v=3&u={enc}")),
        ("LinkedIn", format!("https://www.linkedin.com/shareArticle?url={enc}")),
        ("StumbleUpon", format!("http://www.stumbleupon.com/submit?url={enc}")),
        ("Delicious", format!("https://delicious.com/save?v=5&url={enc}")),
        ("VK", format!("http://vk.com/share.php?url={enc}")),
        ("GoogleImageSearch", format!("https://lens.google.com/uploadbyurl?url={enc}")),
        ("BingVisualSearch", format!("https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:{enc}")),
    ];
    for (service, expected) in cases {
        assert_eq!(
            sharex_uploaders::services::simple_share_url(service, url).as_deref(),
            Some(expected.as_str()),
            "{service}"
        );
    }
    assert_eq!(sharex_uploaders::services::simple_share_url("Email", url), None);
    assert_eq!(sharex_uploaders::services::simple_share_url("Pushbullet", url), None);
    assert_eq!(sharex_uploaders::services::simple_share_url("CustomURLSharingService", url), None);
}

#[test]
fn custom_url_sharing_service_sends_request_and_handles_missing_config() {
    let (address, received) = serve_once(r#"{"ok":true}"#);
    let mut config = UploadersConfig::default();
    config.custom_uploaders_list.push(CustomUploaderItem {
        version: "18.0.0".into(),
        name: "ShareHook".into(),
        destination_type: CustomUploaderDestinationType::URLSharingService,
        request_url: format!("{address}/share"),
        body: CustomUploaderBody::JSON,
        data: r#"{"shared":"{input}"}"#.into(),
        ..Default::default()
    });
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::share_url(&Job::default(), &config, "CustomURLSharingService", "https://example.com/pic.png", &interaction);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(!result.is_url_expected);
    // With an empty URL template, `CustomUploaderItem.ParseResponse` stores the response text in `result.url`.
    assert_eq!(result.url, r#"{"ok":true}"#);
    let request = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
    assert!(request.starts_with("POST /share HTTP/1.1"), "{request}");
    assert!(request.contains(r#"{"shared":"https://example.com/pic.png"}"#), "{request}");

    // Missing custom sharing service reports an invalid config error.
    let missing = sharex_uploaders::share_url(&Job::default(), &UploadersConfig::default(), "CustomURLSharingService", "https://example.com/pic.png", &interaction);
    assert!(missing.is_error());
    assert!(missing.errors_text().contains("Destination settings"));
}

/// The uploader's own `Content-Type` header is the type of its body, but not of a multipart one, which needs its boundary.
#[test]
fn the_uploaders_content_type_header_is_the_bodys() {
    for (body, own, expected) in [
        (CustomUploaderBody::JSON, "application/vnd.api+json", "application/vnd.api+json"),
        (CustomUploaderBody::JSON, "", "application/json"),
        (CustomUploaderBody::Binary, "application/x-shot", "application/x-shot"),
        (CustomUploaderBody::MultipartFormData, "multipart/form-data", "multipart/form-data; boundary="),
    ] {
        let (address, received) = serve_once("{}");
        let mut config = UploadersConfig::default();
        config.custom_uploaders_list.push(CustomUploaderItem {
            version: "18.0.0".into(),
            destination_type: CustomUploaderDestinationType::TextUploader,
            request_url: format!("{address}/up"),
            headers: Some(IndexMap::from([("content-type".to_string(), own.to_string()), ("content-length".to_string(), "1".to_string())])),
            body,
            file_form_name: "file".into(),
            data: "{}".into(),
            ..Default::default()
        });
        let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
        let result = sharex_uploaders::upload_text_to(&Job::default(), &config, "CustomTextUploader", UploadData::from(b"x".to_vec()), "x", "a.txt", &interaction);
        assert!(result.errors.is_empty(), "the upload with {expected} failed");
        let request = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
        let head = request.split("\r\n\r\n").next().unwrap();
        let types: Vec<&str> = head.lines().filter(|l| l.to_ascii_lowercase().starts_with("content-type:")).collect();
        assert_eq!(types.len(), 1, "{expected}");
        assert!(types[0].contains(expected), "{expected}");
        assert_eq!(head.to_ascii_lowercase().matches("\r\ncontent-length:").count(), 1, "{expected}");
    }
}

#[test]
fn pushbullet_url_sharing_sends_basic_auth_link_push() {
    let (address, received) = serve_once(r#"{"iden":"push123"}"#);
    let settings = sharex_uploaders::config::PushbulletSettings {
        user_api_key: "secret-key".into(),
        device_list: vec![sharex_uploaders::config::PushbulletDevice {
            key: Some("dev42".into()),
            name: Some("Phone".into()),
        }],
        selected_device: 0,
    };
    let result = sharex_uploaders::services::pushbullet_push_link(&Job::default(), &settings, &format!("{address}/v2/pushes"), "https://example.com/x");
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(!result.is_url_expected);
    assert_eq!(result.url, "https://example.com/x");
    let request = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
    assert!(request.starts_with("POST /v2/pushes HTTP/1.1"), "{request}");
    // base64("secret-key:") = "c2VjcmV0LWtleTo="
    assert!(request.to_ascii_lowercase().contains("authorization: basic c2vjcmv0lwtleto="), "{request}");
    assert!(request.contains("name=\"device_iden\"\r\n\r\ndev42\r\n"), "{request}");
    assert!(request.contains("name=\"type\"\r\n\r\nlink\r\n"), "{request}");
    assert!(request.contains("name=\"title\"\r\n\r\nShareX: URL share\r\n"), "{request}");
    assert!(request.contains("name=\"url\"\r\n\r\nhttps://example.com/x\r\n"), "{request}");
    assert!(request.contains("name=\"body\"\r\n\r\nhttps://example.com/x\r\n"), "{request}");

    // Missing API key / device fails cleanly without sending.
    let invalid = sharex_uploaders::services::pushbullet_push_link(&Job::default(), &sharex_uploaders::config::PushbulletSettings::default(), &format!("{address}/v2/pushes"), "https://example.com/x");
    assert!(invalid.is_error());
    assert!(invalid.errors_text().contains("Destination settings"));

    // Email with no account set up fails without sending.
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let email = sharex_uploaders::share_url(&Job::default(), &UploadersConfig::default(), "Email", "https://example.com/x", &interaction);
    assert!(email.is_error());
}

#[test]
fn a_utf_16_text_file_is_sent_as_utf_8() {
    let (address, received) = serve_once("{}");
    let mut config = UploadersConfig::default();
    config.custom_uploaders_list.push(CustomUploaderItem {
        version: "18.0.0".into(),
        destination_type: CustomUploaderDestinationType::TextUploader,
        request_url: format!("{address}/up"),
        body: CustomUploaderBody::MultipartFormData,
        file_form_name: "file".into(),
        arguments: Some(IndexMap::from([("text".to_string(), "{input}".to_string())])),
        ..Default::default()
    });
    let file = UploadData::from(b"\xFF\xFEh\0i\0".to_vec());
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    sharex_uploaders::upload(&Job::default(), &config, &custom_destination("", "CustomTextUploader"), sharex_uploaders::DataKind::Text, file, "a.txt", &interaction);
    let request = String::from_utf8(received.lock().unwrap().clone()).unwrap();
    assert_eq!(request.matches("\r\n\r\nhi\r\n").count(), 2, "{request}");
}
