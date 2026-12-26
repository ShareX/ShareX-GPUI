//! Redirects of an upload, followed as .NET's `RedirectHandler` follows them, and requests without a body.

use crate::support::serve_sequence;
use sharex_uploaders::http::{self, Body, Job, Method, Multipart};

/// The method, path and body of each request a server got that answers the first one with `redirect` and the next one
/// with `200 OK`.
fn sent(redirect: &'static str, method: Method, body: Body) -> Vec<String> {
    let (base, recorded) = serve_sequence(vec![(redirect, ""), ("200 OK", "done")]);
    let headers = [("Authorization".to_string(), "Bearer t".to_string()), ("X-Key".to_string(), "k".to_string())];
    let response = http::send(&Job::default(), method, &format!("{base}/a"), &headers, body).unwrap();
    assert_eq!((response.status, response.text.as_str()), (200, "done"));
    assert_eq!(response.url, format!("{base}/b"));
    let recorded = recorded.lock().unwrap();
    assert!(recorded[0].contains("Authorization: Bearer t") && !recorded[1].contains("Authorization"), "{recorded:?}");
    assert!(recorded.iter().all(|r| r.contains("X-Key: k")), "{recorded:?}");
    let line = |r: &String| {
        let (head, body) = r.split_once("\r\n\r\n").unwrap();
        format!("{} {body}", head.split(" HTTP/1.1").next().unwrap())
    };
    recorded.iter().map(line).collect()
}

fn text(body: &str) -> Body {
    Body::Bytes(body.into(), Some("text/plain".into()))
}

#[test]
fn a_308_or_307_sends_the_body_again() {
    assert_eq!(sent("308 Permanent Redirect\r\nLocation: /b", Method::Post, text("data")), ["POST /a data", "POST /b data"]);
    let file = Body::Stream { data: b"file".to_vec().into(), content_type: None };
    assert_eq!(sent("307 Temporary Redirect\r\nLocation: /b", Method::Put, file), ["PUT /a file", "PUT /b file"]);
    let form = Multipart::new(vec![("k".into(), "v".into())]).file("file", "a.txt", b"file".to_vec().into());
    let requests = sent("308 Permanent Redirect\r\nLocation: /b", Method::Post, Body::Multipart(form));
    assert_eq!(requests[0].replacen("/a", "/b", 1), requests[1]);
    assert!(requests[1].contains("\r\nfile\r\n"), "{requests:?}");
}

#[test]
fn a_post_becomes_a_get_and_a_put_stays_one() {
    assert_eq!(sent("302 Found\r\nLocation: /b", Method::Post, text("data")), ["POST /a data", "GET /b "]);
    assert_eq!(sent("301 Moved Permanently\r\nLocation: /b", Method::Put, text("data")), ["PUT /a data", "PUT /b data"]);
    assert_eq!(sent("303 See Other\r\nLocation: /b", Method::Put, text("data")), ["PUT /a data", "GET /b "]);
}

#[test]
fn a_redirect_without_an_address_is_the_answer() {
    // Google's resumable uploads answer each chunk with a 308 that is no redirect.
    let (base, _) = serve_sequence(vec![("308 Resume Incomplete", "more")]);
    let response = http::send(&Job::default(), Method::Put, &base, &[], text("chunk")).unwrap();
    assert_eq!((response.status, response.text.as_str()), (308, "more"));
}

#[test]
fn a_request_without_a_body_says_so_unless_it_never_has_one() {
    let (base, recorded) = serve_sequence(vec![("200 OK", ""); 4]);
    for method in [Method::Post, Method::Put, Method::Get, Method::Delete] {
        http::send(&Job::default(), method, &base, &[], Body::None).unwrap();
    }
    let lengths: Vec<bool> = recorded.lock().unwrap().iter().map(|r| r.contains("Content-Length: 0\r\n")).collect();
    assert_eq!(lengths, [true, true, false, false]);
}
