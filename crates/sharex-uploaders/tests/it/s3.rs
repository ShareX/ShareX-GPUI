//! Tests for Amazon S3 (AWS SigV4, single/multipart upload, ListObjectsV2, DeleteObject) and Lambda.

use sharex_uploaders::UploadData;
use sharex_uploaders::config::{AmazonS3Settings, AmazonS3StorageClass, LambdaSettings};
use sharex_uploaders::http::Method;
use sharex_uploaders::{Job, s3};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

struct MockResp {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: String,
}

impl MockResp {
    fn ok(body: impl Into<String>) -> Self {
        Self { status: "200 OK", headers: Vec::new(), body: body.into() }
    }
    fn ok_etag(etag: &str) -> Self {
        Self { status: "200 OK", headers: vec![("ETag", etag.into())], body: String::new() }
    }
}

fn serve_sequence(responses: Vec<MockResp>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let store = recorded.clone();
    std::thread::spawn(move || {
        for resp in responses {
            let (mut stream, _) = listener.accept().unwrap();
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
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            head.extend(body);
            store.lock().unwrap().push(String::from_utf8_lossy(&head).into_owned());
            let mut raw = format!("HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n", resp.status, resp.body.len());
            for (k, v) in resp.headers {
                raw.push_str(&format!("{k}: {v}\r\n"));
            }
            raw.push_str("\r\n");
            raw.push_str(&resp.body);
            stream.write_all(raw.as_bytes()).unwrap();
        }
    });
    (address, recorded)
}

#[test]
fn sigv4_matches_aws_official_put_object_vector() {
    // Official AWS S3 Signature Version 4 test vector (PUT Object, 2013-05-24T00:00:00Z = 1369353600):
    // https://docs.aws.amazon.com/AmazonS3/latest/API/sig-v4-header-based-auth.html
    let req_data = s3::RequestData {
        scheme: "https://".into(),
        host: "examplebucket.s3.amazonaws.com".into(),
        canonical_uri: "/test%24file.text".into(),
    };
    let payload_hash = sharex_uploaders::crypto::sha256_hex(b"Welcome to Amazon S3.");
    assert_eq!(payload_hash, "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072");
    let extra = vec![
        ("date".into(), "Fri, 24 May 2013 00:00:00 GMT".into()),
        ("x-amz-storage-class".into(), "REDUCED_REDUNDANCY".into()),
    ];
    let headers = s3::create_signed_headers(
        Method::Put,
        &req_data,
        "",
        &payload_hash,
        None,
        &extra,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "us-east-1",
        1_369_353_600,
    );
    let auth = headers.iter().find(|(k, _)| k == "Authorization").unwrap().1.as_str();
    assert_eq!(
        auth,
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,SignedHeaders=date;host;x-amz-content-sha256;x-amz-date;x-amz-storage-class,Signature=98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd"
    );
}

#[test]
fn s3_region_and_url_helpers() {
    let settings = AmazonS3Settings {
        endpoint: Some("https://s3.eu-central-1.amazonaws.com".into()),
        bucket: Some("my-bucket".into()),
        ..Default::default()
    };
    assert_eq!(s3::resolve_region(&settings), "eu-central-1");
    assert_eq!(s3::generate_url(&settings, "shots/a b.png"), "https://s3.eu-central-1.amazonaws.com/my-bucket/shots/a%20b.png");

    let dash = AmazonS3Settings { endpoint: Some("s3-ap-southeast-2.amazonaws.com".into()), ..Default::default() };
    assert_eq!(s3::resolve_region(&dash), "ap-southeast-2");

    let custom = AmazonS3Settings {
        endpoint: Some("s3.amazonaws.com".into()),
        bucket: Some("bkt".into()),
        use_custom_cname: true,
        custom_domain: Some("cdn.example.com".into()),
        object_prefix: Some("img".into()),
        remove_extension_image: true,
        ..Default::default()
    };
    assert_eq!(s3::resolve_region(&custom), "us-east-1");
    let path = s3::get_upload_path(&custom, "shot.png");
    assert_eq!(path, "img/shot");
    assert_eq!(s3::generate_url(&custom, &path), "https://cdn.example.com/img/shot");
}

#[test]
fn s3_single_put_path_style_signed_payload() {
    let (address, recorded) = serve_sequence(vec![MockResp::ok("")]);
    let settings = AmazonS3Settings {
        access_key_id: Some("AKID".into()),
        secret_access_key: Some("SECRET".into()),
        endpoint: Some(address.clone()),
        region: Some("us-west-2".into()),
        use_path_style: true,
        bucket: Some("shots".into()),
        object_prefix: Some("uploads".into()),
        storage_class: AmazonS3StorageClass::STANDARD_IA,
        set_public_acl: true,
        signed_payload: true,
        ..Default::default()
    };

    let result = s3::upload_with_part_size(&Job::default(), &settings, UploadData::from(b"image-data".to_vec()), "pic 1.png", 1024);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(result.is_success);
    assert_eq!(result.url, format!("{address}/shots/uploads/pic%201.png"));

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].starts_with("PUT /shots/uploads/pic%201.png HTTP/1.1"), "{}", reqs[0]);
    let lower = reqs[0].to_ascii_lowercase();
    assert!(lower.contains("x-amz-storage-class: standard_ia"), "{}", reqs[0]);
    assert!(lower.contains("x-amz-acl: public-read"), "{}", reqs[0]);
    assert!(lower.contains("authorization: aws4-hmac-sha256 credential=akid/"), "{}", reqs[0]);
    assert!(reqs[0].contains("image-data"), "{}", reqs[0]);
}

/// A file is sent from disk in parts, each signed with the hash of its own bytes.
#[test]
fn s3_multipart_upload_streams_a_file() {
    let (address, recorded) = serve_sequence(vec![
        MockResp::ok("<InitiateMultipartUploadResult><UploadId>up-1</UploadId></InitiateMultipartUploadResult>"),
        MockResp::ok_etag("\"etag-1\""),
        MockResp::ok_etag("\"etag-2\""),
        MockResp::ok("<CompleteMultipartUploadResult/>"),
    ]);
    let settings = AmazonS3Settings {
        access_key_id: Some("AKID".into()),
        secret_access_key: Some("SECRET".into()),
        endpoint: Some(address),
        use_path_style: true,
        bucket: Some("media".into()),
        object_prefix: Some(String::new()),
        use_multipart_upload: true,
        // One after another: the server here gives its answers in order.
        multipart_concurrency: 1,
        signed_payload: true,
        set_public_acl: false,
        ..Default::default()
    };
    let dir = std::env::temp_dir().join(format!("sharex-s3-stream-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.bin");
    std::fs::write(&path, b"0123456789").unwrap();
    let result = s3::upload_with_part_size(&Job::default(), &settings, UploadData::from_file(&path).unwrap(), "big.bin", 6);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    for (req, part) in [(&reqs[1], "012345"), (&reqs[2], "6789")] {
        assert!(req.ends_with(&format!("\r\n\r\n{part}")), "{req}");
        let hash = sharex_uploaders::crypto::sha256_hex(part.as_bytes());
        assert!(req.to_ascii_lowercase().contains(&format!("x-amz-content-sha256: {hash}")), "{req}");
    }
}

/// Parts are sent several at a time, completed in their order, and their progress is that of the whole file.
#[test]
fn s3_multipart_upload_sends_parts_at_once() {
    let mut answers = vec![MockResp::ok("<InitiateMultipartUploadResult><UploadId>up-1</UploadId></InitiateMultipartUploadResult>")];
    answers.extend((0..5).map(|_| MockResp::ok_etag("\"etag\"")));
    answers.push(MockResp::ok("<CompleteMultipartUploadResult/>"));
    let (address, recorded) = serve_sequence(answers);
    let settings = AmazonS3Settings {
        access_key_id: Some("AKID".into()),
        secret_access_key: Some("SECRET".into()),
        endpoint: Some(address),
        use_path_style: true,
        bucket: Some("media".into()),
        object_prefix: Some(String::new()),
        use_multipart_upload: true,
        multipart_concurrency: 3,
        set_public_acl: false,
        ..Default::default()
    };
    let positions: Arc<Mutex<Vec<u64>>> = Arc::default();
    let seen = positions.clone();
    let job = Job { progress: Some(Arc::new(move |p| seen.lock().unwrap().push(p.position))), ..Job::default() };
    let result = s3::upload_with_part_size(&job, &settings, UploadData::from(b"0123456789".to_vec()), "big.bin", 2);
    assert!(result.is_success, "{:?}", result.errors);
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 7);
    for (number, bytes) in [(1, "01"), (2, "23"), (3, "45"), (4, "67"), (5, "89")] {
        let part = reqs.iter().find(|r| r.starts_with(&format!("PUT /media/big.bin?partNumber={number}&"))).expect("every part is sent");
        assert!(part.ends_with(&format!("\r\n\r\n{bytes}")), "{part}");
    }
    let order: Vec<_> = reqs[6].match_indices("<PartNumber>").map(|(at, tag)| reqs[6].as_bytes()[at + tag.len()] - b'0').collect();
    assert_eq!(order, [1, 2, 3, 4, 5]);
    let positions = positions.lock().unwrap();
    assert!(positions.is_sorted(), "{positions:?}");
    assert_eq!(positions.last(), Some(&10));
}

#[test]
fn s3_multipart_upload_and_abort_on_failure() {
    // 1. Successful 2-part multipart upload: initiate -> part 1 -> part 2 -> complete.
    let (address, recorded) = serve_sequence(vec![
        MockResp::ok("<InitiateMultipartUploadResult><UploadId>up-123</UploadId></InitiateMultipartUploadResult>"),
        MockResp::ok_etag("\"etag-1\""),
        MockResp::ok_etag("\"etag-2\""),
        MockResp::ok("<CompleteMultipartUploadResult/>"),
    ]);
    let settings = AmazonS3Settings {
        access_key_id: Some("AKID".into()),
        secret_access_key: Some("SECRET".into()),
        endpoint: Some(address),
        use_path_style: true,
        bucket: Some("media".into()),
        object_prefix: Some(String::new()),
        use_multipart_upload: true,
        // One after another: the server here gives its answers in order.
        multipart_concurrency: 1,
        set_public_acl: false,
        ..Default::default()
    };
    let result = s3::upload_with_part_size(&Job::default(), &settings, UploadData::from(b"0123456789".to_vec()), "big.bin", 6);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(result.is_success);
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    assert!(reqs[0].starts_with("POST /media/big.bin?uploads= HTTP/1.1"), "{}", reqs[0]);
    assert!(reqs[1].starts_with("PUT /media/big.bin?partNumber=1&uploadId=up-123 HTTP/1.1"), "{}", reqs[1]);
    assert!(reqs[2].starts_with("PUT /media/big.bin?partNumber=2&uploadId=up-123 HTTP/1.1"), "{}", reqs[2]);
    assert!(reqs[3].starts_with("POST /media/big.bin?uploadId=up-123 HTTP/1.1"), "{}", reqs[3]);
    assert!(reqs[3].contains("<PartNumber>1</PartNumber><ETag>&quot;etag-1&quot;</ETag>"), "{}", reqs[3]);
    assert!(reqs[3].contains("<PartNumber>2</PartNumber><ETag>&quot;etag-2&quot;</ETag>"), "{}", reqs[3]);

    // 2. Failing part triggers DELETE abort.
    let (addr2, rec2) = serve_sequence(vec![
        MockResp::ok("<InitiateMultipartUploadResult><UploadId>up-fail</UploadId></InitiateMultipartUploadResult>"),
        MockResp { status: "500 Internal Server Error", headers: Vec::new(), body: "<Error/>".into() },
        MockResp::ok(""),
    ]);
    let s2 = AmazonS3Settings { endpoint: Some(addr2), ..settings };
    let failed = s3::upload_with_part_size(&Job::default(), &s2, UploadData::from(b"abc".to_vec()), "bad.bin", 6);
    assert!(failed.is_error());
    let reqs2 = rec2.lock().unwrap();
    assert_eq!(reqs2.len(), 3);
    assert!(reqs2[2].starts_with("DELETE /media/bad.bin?uploadId=up-fail HTTP/1.1"), "{}", reqs2[2]);
}

#[test]
fn s3_list_objects_and_delete_and_lambda_upload() {
    let list_xml = r#"<ListBucketResult><IsTruncated>false</IsTruncated>
        <CommonPrefixes><Prefix>shots%2F2026%2F</Prefix></CommonPrefixes>
        <Contents><Key>shots%2Fhello+world.png</Key><Size>42</Size><LastModified>2026-11-20T00:00:00Z</LastModified></Contents>
    </ListBucketResult>"#;
    let (address, recorded) = serve_sequence(vec![MockResp::ok(list_xml), MockResp::ok(""), MockResp::ok(r#"{"url":"abc123.png"}"#)]);
    let settings = AmazonS3Settings {
        access_key_id: Some("AKID".into()),
        secret_access_key: Some("SECRET".into()),
        endpoint: Some(address.clone()),
        use_path_style: true,
        bucket: Some("bkt".into()),
        ..Default::default()
    };
    let objs = s3::list_objects(&Job::default(), &settings, "shots/", "/").unwrap();
    assert_eq!(objs.len(), 2);
    assert!(objs[0].is_folder && objs[0].key == "shots/2026/");
    assert!(!objs[1].is_folder && objs[1].key == "shots/hello world.png" && objs[1].size == Some(42));
    s3::delete_object(&Job::default(), &settings, "shots/hello world.png").unwrap();

    // Lambda uploader (including legacy λ.pw normalization).
    let lambda = LambdaSettings { user_api_key: "lam-key".into(), upload_url: "https://λ.pw/".into() };
    let lres = s3::lambda_upload_to(&Job::default(), &lambda, UploadData::from(b"data".to_vec()), "f.png", &format!("{address}/api/upload"));
    assert!(lres.errors.is_empty(), "{:?}", lres.errors);
    assert_eq!(lres.url, "https://lbda.net/abc123.png");
    let reqs = recorded.lock().unwrap();
    assert!(reqs[2].starts_with("PUT /api/upload HTTP/1.1"), "{}", reqs[2]);
    assert!(reqs[2].contains("name=\"api_key\"\r\n\r\nlam-key\r\n"), "{}", reqs[2]);
}

#[test]
fn s3_tells_the_url_before_it_sends_the_file() {
    // `OnEarlyURLCopyRequested(resultURL)`: the URL is known, and told, before the request is made.
    let (address, recorded) = serve_sequence(vec![MockResp::ok("")]);
    let settings = AmazonS3Settings {
        access_key_id: Some("AKID".into()),
        secret_access_key: Some("SECRET".into()),
        endpoint: Some(address.clone()),
        region: Some("us-west-2".into()),
        use_path_style: true,
        bucket: Some("shots".into()),
        ..Default::default()
    };
    let told: Arc<Mutex<Vec<(String, usize)>>> = Arc::default();
    let (seen, requests) = (told.clone(), recorded.clone());
    let job = Job { early_url: Some(Arc::new(move |url: &str| seen.lock().unwrap().push((url.to_string(), requests.lock().unwrap().len())))), ..Job::default() };
    let result = s3::upload_with_part_size(&job, &settings, UploadData::from(b"image-data".to_vec()), "early.png", 1024);
    assert!(result.is_success, "{:?}", result.errors);
    // Once, with the URL the upload ends with, while no request had reached the server yet.
    assert_eq!(*told.lock().unwrap(), [(result.url.clone(), 0)]);
    // Without a listener nothing is told.
    Job::default().early_url_known("https://example.com/x");
    let empty: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = empty.clone();
    let job = Job { early_url: Some(Arc::new(move |url: &str| sink.lock().unwrap().push(url.into()))), ..Job::default() };
    job.early_url_known("");
    assert!(empty.lock().unwrap().is_empty(), "an empty URL is not told");
}

/// The Remote storage browser's Amazon S3 storage against an in-memory fake bucket (path style, one request per
/// connection): `ListObjectsV2` with prefix, delimiter, `max-keys` and pages, `GET`, `PUT`, `PUT` with
/// `x-amz-copy-source` and `DELETE`.
mod remote_storage {
    use super::*;
    use sharex_uploaders::remote_storage::{s3_provider, RemoteStorageError, RemoteStorageItem, RemoteStorageProvider};
    use sharex_uploaders::url;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Bucket {
        objects: BTreeMap<String, Vec<u8>>,
        /// Method, path and query, and the request's headers in lower case.
        requests: Vec<(String, Vec<(String, String)>)>,
        page_size: usize,
        /// A copy from this key fails with a 500.
        fail_copy_from: Option<String>,
    }

    struct FakeS3 {
        endpoint: String,
        bucket: Arc<Mutex<Bucket>>,
    }

    fn start(objects: &[(&str, &[u8])]) -> FakeS3 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let bucket = Arc::new(Mutex::new(Bucket { page_size: 1000, ..Default::default() }));
        bucket.lock().unwrap().objects.extend(objects.iter().map(|(k, v)| (k.to_string(), v.to_vec())));
        let b = bucket.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                let b = b.clone();
                std::thread::spawn(move || serve(stream, &b));
            }
        });
        FakeS3 { endpoint, bucket }
    }

    fn serve(mut stream: std::net::TcpStream, bucket: &Mutex<Bucket>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).is_err() {
            return;
        }
        let mut headers = Vec::new();
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            let (k, v) = line.split_once(':').unwrap();
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
            if k == "content-length" {
                length = v.parse().unwrap();
            }
            headers.push((k, v));
        }
        let mut body = vec![0u8; length];
        reader.read_exact(&mut body).unwrap();
        let mut parts = request_line.split_whitespace();
        let (method, target) = (parts.next().unwrap().to_string(), parts.next().unwrap().to_string());
        let (path, _) = target.split_once('?').unwrap_or((&target, ""));
        let key = url::url_decode(path.trim_start_matches('/').split_once('/').map_or("", |(_, k)| k));
        let query: BTreeMap<String, String> = url::parse_query(&target).into_iter().collect();
        let header = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        let (status, reply): (&str, Vec<u8>) = {
            let mut b = bucket.lock().unwrap();
            b.requests.push((format!("{method} {target}"), headers.clone()));
            match method.as_str() {
                "GET" if key.is_empty() => ("200 OK", list(&b, &query).into_bytes()),
                "GET" => match b.objects.get(&key) {
                    Some(data) => ("200 OK", data.clone()),
                    None => ("404 Not Found", b"<Error><Code>NoSuchKey</Code></Error>".to_vec()),
                },
                "PUT" => match header("x-amz-copy-source") {
                    Some(source) => {
                        let source = url::url_decode(&source);
                        let source = source.trim_start_matches('/').split_once('/').map_or(String::new(), |(_, k)| k.to_string());
                        if b.fail_copy_from.as_deref() == Some(source.as_str()) {
                            ("500 Internal Server Error", b"<Error><Code>InternalError</Code></Error>".to_vec())
                        } else if let Some(data) = b.objects.get(&source).cloned() {
                            b.objects.insert(key, data);
                            ("200 OK", b"<CopyObjectResult><ETag>\"x\"</ETag></CopyObjectResult>".to_vec())
                        } else {
                            ("404 Not Found", b"<Error><Code>NoSuchKey</Code></Error>".to_vec())
                        }
                    }
                    None => {
                        b.objects.insert(key, body);
                        ("200 OK", Vec::new())
                    }
                },
                "DELETE" => {
                    b.objects.remove(&key);
                    ("204 No Content", Vec::new())
                }
                _ => ("405 Method Not Allowed", Vec::new()),
            }
        };
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&reply);
    }

    /// A `ListBucketResult` page, keys URL-encoded as `encoding-type=url` asks.
    fn list(b: &Bucket, query: &BTreeMap<String, String>) -> String {
        let prefix = query.get("prefix").cloned().unwrap_or_default();
        let delimiter = query.get("delimiter").cloned().unwrap_or_default();
        let mut entries: Vec<(String, bool, usize)> = Vec::new();
        for (key, data) in b.objects.range(prefix.clone()..).take_while(|(k, _)| k.starts_with(&prefix)) {
            let rest = &key[prefix.len()..];
            match rest.find(&delimiter).filter(|_| !delimiter.is_empty()) {
                Some(i) => {
                    let common = format!("{prefix}{}", &rest[..i + delimiter.len()]);
                    if !entries.iter().any(|(k, f, _)| *f && *k == common) {
                        entries.push((common, true, 0));
                    }
                }
                None => entries.push((key.clone(), false, data.len())),
            }
        }
        let start: usize = query.get("continuation-token").map_or(0, |t| t.parse().unwrap());
        let max: usize = query.get("max-keys").map_or(1000, |m| m.parse().unwrap());
        let take = b.page_size.min(max);
        let page = &entries[start.min(entries.len())..(start + take).min(entries.len())];
        let truncated = start + take < entries.len();
        let mut xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><IsTruncated>{truncated}</IsTruncated>");
        if truncated {
            xml.push_str(&format!("<NextContinuationToken>{}</NextContinuationToken>", start + take));
        }
        for (key, is_prefix, size) in page {
            let key = url::url_encode(key, true);
            if *is_prefix {
                xml.push_str(&format!("<CommonPrefixes><Prefix>{key}</Prefix></CommonPrefixes>"));
            } else {
                xml.push_str(&format!("<Contents><Key>{key}</Key><LastModified>2026-11-20T10:00:00.000Z</LastModified><Size>{size}</Size></Contents>"));
            }
        }
        xml.push_str("</ListBucketResult>");
        xml
    }

    fn settings(endpoint: &str) -> AmazonS3Settings {
        AmazonS3Settings {
            access_key_id: Some("AKID".into()),
            secret_access_key: Some("SECRET".into()),
            endpoint: Some(endpoint.into()),
            region: Some("us-east-1".into()),
            use_path_style: true,
            bucket: Some("bkt".into()),
            storage_class: AmazonS3StorageClass::STANDARD_IA,
            ..Default::default()
        }
    }

    fn seeded() -> (FakeS3, Box<dyn RemoteStorageProvider>) {
        let fake = start(&[
            ("root.txt", b"hello"),
            ("shots/", b""),
            ("shots/a b.png", b"\x00\x01png"),
            ("shots/2026/x.png", b"x"),
            ("shots/2026/deep/y.png", b"y"),
            ("empty/", b""),
        ]);
        let p = s3_provider(settings(&fake.endpoint), true);
        (fake, p)
    }

    fn folder(path: &str) -> RemoteStorageItem {
        RemoteStorageItem { name: path.trim_end_matches('/').rsplit('/').next().unwrap().into(), path: path.into(), is_folder: true, size: None, modified: None }
    }

    fn file(path: &str) -> RemoteStorageItem {
        RemoteStorageItem { is_folder: false, ..folder(path) }
    }

    fn names(items: &[RemoteStorageItem]) -> Vec<(&str, &str, bool)> {
        items.iter().map(|i| (i.name.as_str(), i.path.as_str(), i.is_folder)).collect()
    }

    fn keys(fake: &FakeS3) -> Vec<String> {
        fake.bucket.lock().unwrap().objects.keys().cloned().collect()
    }

    fn requests(fake: &FakeS3) -> Vec<String> {
        fake.bucket.lock().unwrap().requests.iter().map(|(r, _)| r.clone()).collect()
    }

    #[test]
    fn lists_folders_and_files_of_a_prefix_on_every_page() {
        let (fake, p) = seeded();
        fake.bucket.lock().unwrap().page_size = 2;
        let job = Job::default();
        let root = p.items(&job, "").unwrap();
        assert_eq!(names(&root), [("empty", "empty/", true), ("shots", "shots/", true), ("root.txt", "root.txt", false)]);
        assert_eq!(root[2].size, Some(5));
        assert_eq!(root[2].modified.unwrap().to_rfc3339(), "2026-11-20T10:00:00+00:00");
        let shots = p.items(&job, "/shots").unwrap();
        assert_eq!(names(&shots), [("2026", "shots/2026/", true), ("a b.png", "shots/a b.png", false)]);
        let reqs = requests(&fake);
        assert!(reqs.iter().any(|r| r.contains("continuation-token=2")), "{reqs:?}");
        assert!(reqs.iter().any(|r| r.contains("delimiter=%2F") && r.contains("prefix=shots%2F")), "{reqs:?}");

        assert!(p.has_children(&job, &folder("shots/")).unwrap());
        assert!(!p.has_children(&job, &folder("empty/")).unwrap(), "a folder marker alone is not a child");
        let last = requests(&fake).pop().unwrap();
        assert!(last.contains("max-keys=2") && !last.contains("delimiter"), "{last}");
        assert!(matches!(p.has_children(&job, &file("root.txt")), Err(RemoteStorageError::Invalid(_))));
    }

    #[test]
    fn downloads_uploads_and_creates_folders() {
        let (fake, p) = seeded();
        let job = Job::default();
        let mut out = Vec::new();
        p.download(&job, &file("shots/a b.png"), &mut out).unwrap();
        assert_eq!(out, b"\x00\x01png");
        match p.download(&job, &file("shots/missing.png"), &mut Vec::new()) {
            Err(RemoteStorageError::Failed(m)) => assert!(m.contains("404"), "{m}"),
            other => panic!("{other:?}"),
        }

        p.upload(&job, "shots", "new file.png", &UploadData::from(b"\x89PNG")).unwrap();
        assert_eq!(fake.bucket.lock().unwrap().objects.get("shots/new file.png").unwrap(), b"\x89PNG");
        let (line, headers) = fake.bucket.lock().unwrap().requests.last().cloned().unwrap();
        assert!(line.starts_with("PUT /bkt/shots/new%20file.png"), "{line}");
        assert!(headers.contains(&("content-type".into(), "image/png".into())), "{headers:?}");
        assert!(headers.contains(&("x-amz-storage-class".into(), "STANDARD_IA".into())), "{headers:?}");

        p.create_folder(&job, "shots/", "New").unwrap();
        assert_eq!(fake.bucket.lock().unwrap().objects.get("shots/New/").map(Vec::len), Some(0));
        assert!(matches!(p.create_folder(&job, "", "a/b"), Err(RemoteStorageError::Invalid(_))));
    }

    #[test]
    fn renames_copy_then_delete_and_deletes_take_everything_under_a_folder() {
        let (fake, p) = seeded();
        let job = Job::default();
        p.rename(&job, &file("shots/a b.png"), "c d.png").unwrap();
        let copy = fake.bucket.lock().unwrap().requests.iter().find(|(r, _)| r.starts_with("PUT")).cloned().unwrap();
        assert!(copy.1.contains(&("x-amz-copy-source".into(), "/bkt/shots/a%20b.png".into())), "{:?}", copy.1);
        assert!(keys(&fake).contains(&"shots/c d.png".to_string()) && !keys(&fake).contains(&"shots/a b.png".to_string()));

        p.rename(&job, &folder("shots/"), "pics").unwrap();
        assert_eq!(keys(&fake), ["empty/", "pics/", "pics/2026/deep/y.png", "pics/2026/x.png", "pics/c d.png", "root.txt"]);

        p.delete(&job, &folder("pics/2026/")).unwrap();
        assert_eq!(keys(&fake), ["empty/", "pics/", "pics/c d.png", "root.txt"]);
        p.delete(&job, &file("root.txt")).unwrap();
        p.delete(&job, &folder("pics/")).unwrap();
        assert_eq!(keys(&fake), ["empty/"]);
    }

    #[test]
    fn a_folder_rename_that_fails_removes_the_copies_it_made() {
        let (fake, p) = seeded();
        fake.bucket.lock().unwrap().fail_copy_from = Some("shots/a b.png".into());
        let before = keys(&fake);
        // The objects are copied in key order: `shots/` and `shots/2026/...` are copied before `shots/a b.png` fails.
        assert!(matches!(p.rename(&Job::default(), &folder("shots/"), "pics"), Err(RemoteStorageError::Failed(_))));
        assert_eq!(keys(&fake), before, "the copies are removed and the originals kept");
    }

    #[test]
    fn urls_paths_and_a_cancelled_job() {
        let (fake, p) = seeded();
        assert_eq!(p.display_name(), "Amazon S3");
        assert_eq!(p.root_display_name(), "bkt");
        assert_eq!(p.display_path("shots"), "s3://bkt/shots/");
        assert_eq!(p.parent_path("shots/2026/"), Some("shots/".into()));
        assert_eq!(p.url(&file("shots/a b.png")), Some(format!("{}/bkt/shots/a%20b.png", fake.endpoint)));
        assert_eq!(p.url(&folder("shots/")), None);

        let job = Job::default();
        job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(p.items(&job, ""), Err(RemoteStorageError::Cancelled));
        assert_eq!(p.delete(&job, &folder("shots/")), Err(RemoteStorageError::Cancelled));
        assert!(requests(&fake).is_empty());

        let off = s3_provider(settings(&fake.endpoint), false);
        assert_eq!(off.upload(&Job::default(), "", "a.txt", &UploadData::from(b"x")), Err(RemoteStorageError::Invalid("Uploading is disabled.".into())));
    }
}
