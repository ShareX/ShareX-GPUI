//! Sends requests through a fake proxy and checks where they went: the absolute-form request line
//! and the credentials for the proxy after its 407 (`ProxyInfo.GetWebProxy`), local targets direct
//! (`BypassOnLocal`), no proxy credentials on a redirect hop that leaves the proxy, and SOCKS4,
//! SOCKS4a and SOCKS5 proxies (#1638).

use sharex_uploaders::http::{Body, Job, Method, ProxySettings};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// Serves one request per response, in order, and returns everything it received.
fn serve(responses: Vec<String>) -> (String, Arc<Mutex<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let received = Arc::new(Mutex::new(Vec::new()));
    let store = received.clone();
    std::thread::spawn(move || {
        for response in responses {
            let Ok((stream, _)) = listener.accept() else { return };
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
            store.lock().unwrap().extend_from_slice(&head);
            let mut stream = stream;
            write!(stream, "{response}").unwrap();
        }
    });
    (address, received)
}

fn ok(body: &'static str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

/// A 407 asking for Basic, closing the connection as many proxies do.
fn sign_in_first() -> String {
    "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"rig\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
}

fn redirect(location: &str) -> String {
    format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
}

fn port(address: &str) -> i64 {
    address.rsplit(':').next().unwrap().parse().unwrap()
}

fn received(received: &Arc<Mutex<Vec<u8>>>) -> String {
    String::from_utf8_lossy(&received.lock().unwrap()).into_owned()
}

fn manual_job(proxy_port: i64, username: &str, password: &str) -> Job {
    let settings = ProxySettings { method: "Manual".into(), host: "127.0.0.1".into(), port: proxy_port, username: username.into(), password: password.into() };
    Job { proxy: Some(settings), ..Default::default() }
}

#[test]
fn request_goes_through_the_manual_proxy() {
    let (proxy_address, got) = serve(vec![sign_in_first(), ok("ok")]);
    let job = manual_job(port(&proxy_address), "user", "pass");
    // 192.0.2.1 is a documentation address: the proxy answers, so it is never reached.
    let response = sharex_uploaders::http::send(&job, Method::Post, "http://192.0.2.1:9/upload", &[], Body::None).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.text, "ok");
    let request = received(&got);
    // A request through an HTTP proxy carries the target in absolute form, and the credentials once the proxy
    // asks for them, as .NET sends them.
    let (first, second) = request.split_once("\r\n\r\n").unwrap();
    assert!(first.starts_with("POST http://192.0.2.1:9/upload HTTP/1.1"), "{request}");
    assert!(!first.to_ascii_lowercase().contains("proxy-authorization"), "{request}");
    assert!(second.starts_with("POST http://192.0.2.1:9/upload HTTP/1.1"), "{request}");
    assert_eq!(second.matches("Proxy-Authorization:").count(), 1, "{request}");
    assert!(second.contains("Proxy-Authorization: Basic dXNlcjpwYXNz"), "{request}");
}

#[test]
fn proxy_without_credentials_does_not_authenticate() {
    let (proxy_address, got) = serve(vec![ok("ok")]);
    let job = manual_job(port(&proxy_address), "", "");
    sharex_uploaders::http::send(&job, Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap();
    let request = received(&got);
    assert!(request.starts_with("GET http://192.0.2.1:9/x HTTP/1.1"), "{request}");
    assert!(!request.to_ascii_lowercase().contains("proxy-authorization"), "{request}");
}

#[test]
fn local_targets_bypass_the_proxy() {
    let (target, got_target) = serve(vec![ok("direct")]);
    let (proxy_address, got_proxy) = serve(vec![ok("should not happen")]);
    // `BypassOnLocal`: the proxy is configured, but a localhost target is reached directly.
    let job = manual_job(port(&proxy_address), "user", "pass");
    let response = sharex_uploaders::http::send(&job, Method::Get, &format!("{target}/x"), &[], Body::None).unwrap();
    assert_eq!(response.text, "direct");
    let request = received(&got_target);
    assert!(request.starts_with("GET /x HTTP/1.1"), "{request}");
    assert!(!request.to_ascii_lowercase().contains("proxy-authorization"), "{request}");
    assert_eq!(received(&got_proxy), "");
}

#[test]
fn redirect_hops_never_carry_the_proxy_authorization() {
    let (target, got_target) = serve(vec![ok("second")]);
    let (proxy_address, got_proxy) = serve(vec![sign_in_first(), redirect(&format!("{target}/hop"))]);
    let job = manual_job(port(&proxy_address), "user", "pass");
    let response = sharex_uploaders::http::send(&job, Method::Get, "http://192.0.2.1:9/first", &[], Body::None).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.text, "second");
    // The proxy got the first hop in absolute form, authenticated for itself.
    let first = received(&got_proxy);
    assert!(first.starts_with("GET http://192.0.2.1:9/first HTTP/1.1"), "{first}");
    assert!(first.contains("Basic dXNlcjpwYXNz"), "{first}");
    // The redirect target is local, so the second hop left the proxy: it went direct, and the
    // request it received carries no proxy credentials.
    let second = received(&got_target);
    assert!(second.starts_with("GET /hop HTTP/1.1"), "{second}");
    assert!(!second.to_ascii_lowercase().contains("proxy-authorization"), "{second}");
}

#[test]
fn redirect_hops_between_http_targets_stay_authenticated() {
    // A proxy usually wants the credentials on every request, so each http hop carries them: the first after the
    // 407, the second with the request, as Basic has worked by then.
    let (proxy_address, got_proxy) = serve(vec![sign_in_first(), redirect("http://192.0.2.1:9/second"), ok("second")]);
    let job = manual_job(port(&proxy_address), "user", "pass");
    let response = sharex_uploaders::http::send(&job, Method::Get, "http://192.0.2.1:9/first", &[], Body::None).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.text, "second");
    let all = received(&got_proxy);
    assert!(all.starts_with("GET http://192.0.2.1:9/first HTTP/1.1"), "{all}");
    assert!(all.contains("GET http://192.0.2.1:9/second HTTP/1.1"), "{all}");
    assert_eq!(all.matches("Basic dXNlcjpwYXNz").count(), 2, "{all}");
}

#[test]
fn redirect_hops_resolve_dot_segments() {
    let (proxy_address, got_proxy) = serve(vec![redirect("/a/./b/../hop"), ok("done")]);
    let job = manual_job(port(&proxy_address), "", "");
    let response = sharex_uploaders::http::send(&job, Method::Get, "http://192.0.2.1:9/first", &[], Body::None).unwrap();
    assert_eq!(response.text, "done");
    // The `.` and `..` segments are resolved, as the client's own redirects would resolve them.
    let all = received(&got_proxy);
    assert!(all.contains("GET http://192.0.2.1:9/a/hop HTTP/1.1"), "{all}");
    assert!(!all.contains(".."), "{all}");
}

#[test]
fn redirects_stop_when_the_job_is_cancelled() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        while reader.read_line(&mut line).is_ok() && line != "\r\n" {
            line.clear();
        }
        // Cancel between the hops, before the redirect answer is on the wire.
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = write!(
            stream,
            "HTTP/1.1 302 Found\r\nLocation: http://192.0.2.1:9/second\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    });
    let job = manual_job(port(&address), "", "");
    let job = Job { cancel, ..job };
    let error = sharex_uploaders::http::send(&job, Method::Get, "http://192.0.2.1:9/first", &[], Body::None).unwrap_err();
    assert!(error.to_string().contains("cancelled"), "{error}");
}

#[test]
fn bracketed_ipv6_proxies_work() {
    let Ok(listener) = TcpListener::bind("[::1]:0") else {
        eprintln!("no IPv6 loopback on this host; skipped");
        return;
    };
    let port = listener.local_addr().unwrap().port();
    let got: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let store = got.clone();
    std::thread::spawn(move || {
        // A 407 first, then the answer to the request that signs in.
        for response in [sign_in_first(), "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_string()] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = Vec::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                head.extend_from_slice(line.as_bytes());
                if line == "\r\n" {
                    break;
                }
            }
            *store.lock().unwrap() = head;
            let _ = write!(stream, "{response}");
        }
    });
    let settings = ProxySettings { method: "Manual".into(), host: "[::1]".into(), port: port as i64, username: "user".into(), password: "pass".into() };
    let job = Job { proxy: Some(settings), ..Default::default() };
    // The relay that signs in connects to the proxy on [::1] itself.
    let response = sharex_uploaders::http::send(&job, Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap();
    assert_eq!(response.text, "ok");
    let request = String::from_utf8_lossy(&got.lock().unwrap()).into_owned();
    assert!(request.contains("GET http://192.0.2.1:9/x HTTP/1.1"), "{request}");
    assert!(request.contains("Proxy-Authorization: Basic dXNlcjpwYXNz"), "{request}");
}

/// What a fake SOCKS proxy saw: the version, the target it was asked for and the credentials.
#[derive(Debug, Default, PartialEq)]
struct SocksRequest {
    version: u8,
    target: String,
    port: u16,
    user: Option<(String, String)>,
    /// The SOCKS4 user id.
    user_id: String,
}

/// A SOCKS4/4a/5 proxy for one connection that answers the request itself after the handshake, as
/// if it were the target, with the request line it got. With `credentials` set, SOCKS5 asks for
/// them and refuses others.
fn socks(credentials: Option<(&'static str, &'static str)>) -> (i64, Arc<Mutex<SocksRequest>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port() as i64;
    let seen = Arc::new(Mutex::new(SocksRequest::default()));
    let store = seen.clone();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let byte = |s: &mut std::net::TcpStream| {
            let mut b = [0u8; 1];
            s.read_exact(&mut b).unwrap();
            b[0]
        };
        let mut seen = SocksRequest { version: byte(&mut s), ..Default::default() };
        if seen.version == 4 {
            assert_eq!(byte(&mut s), 1, "CONNECT");
            let mut rest = [0u8; 6];
            s.read_exact(&mut rest).unwrap();
            seen.port = u16::from_be_bytes([rest[0], rest[1]]);
            let ip = std::net::Ipv4Addr::new(rest[2], rest[3], rest[4], rest[5]);
            let until_nul = |s: &mut std::net::TcpStream| {
                let mut out = Vec::new();
                loop {
                    let b = byte(s);
                    if b == 0 {
                        return String::from_utf8(out).unwrap();
                    }
                    out.push(b);
                }
            };
            seen.user_id = until_nul(&mut s);
            // SOCKS4a: 0.0.0.x with the name after the user id.
            seen.target = if ip.octets()[..3] == [0, 0, 0] && ip.octets()[3] != 0 { until_nul(&mut s) } else { ip.to_string() };
            s.write_all(&[0, 0x5a, 0, 0, 0, 0, 0, 0]).unwrap();
        } else {
            let methods = byte(&mut s);
            let mut offered = vec![0u8; methods as usize];
            s.read_exact(&mut offered).unwrap();
            if let Some((user, password)) = credentials {
                assert!(offered.contains(&2), "{offered:?}");
                s.write_all(&[5, 2]).unwrap();
                assert_eq!(byte(&mut s), 1);
                let field = |s: &mut std::net::TcpStream| {
                    let mut out = vec![0u8; byte(s) as usize];
                    s.read_exact(&mut out).unwrap();
                    String::from_utf8(out).unwrap()
                };
                let given = (field(&mut s), field(&mut s));
                let good = given == (user.to_string(), password.to_string());
                seen.user = Some(given);
                if !good {
                    // Recorded before the refusal: the client fails as soon as it reads it, and the test then reads
                    // what was seen.
                    *store.lock().unwrap() = seen;
                    s.write_all(&[1, 1]).unwrap();
                    return;
                }
                s.write_all(&[1, 0]).unwrap();
            } else {
                s.write_all(&[5, 0]).unwrap();
            }
            let mut head = [0u8; 4];
            s.read_exact(&mut head).unwrap();
            assert_eq!(head[1], 1, "CONNECT");
            seen.target = match head[3] {
                1 => {
                    let mut a = [0u8; 4];
                    s.read_exact(&mut a).unwrap();
                    std::net::Ipv4Addr::from(a).to_string()
                }
                3 => {
                    let mut name = vec![0u8; byte(&mut s) as usize];
                    s.read_exact(&mut name).unwrap();
                    String::from_utf8(name).unwrap()
                }
                other => panic!("address type {other}"),
            };
            let mut port = [0u8; 2];
            s.read_exact(&mut port).unwrap();
            seen.port = u16::from_be_bytes(port);
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        }
        *store.lock().unwrap() = seen;
        let mut reader = BufReader::new(s.try_clone().unwrap());
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
        }
        // The body is read before answering: closing with unread bytes resets the connection on Linux.
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let first = first.trim_end();
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{first}", first.len());
    });
    (port, seen)
}

fn socks_job(scheme: &str, port: i64, username: &str, password: &str) -> Job {
    let settings = ProxySettings { method: "Manual".into(), host: format!("{scheme}://127.0.0.1"), port, username: username.into(), password: password.into() };
    Job { proxy: Some(settings), ..Default::default() }
}

#[test]
fn socks5_proxies_get_the_host_name_and_the_credentials() {
    // socks5 and socks5h both let the proxy resolve the name, as .NET does for both.
    for scheme in ["socks5", "socks5h", "SOCKS5"] {
        let (port, seen) = socks(Some(("user", "pass")));
        let response = sharex_uploaders::http::send(&socks_job(scheme, port, "user", "pass"), Method::Get, "http://upload.sharex.test:8772/x?y=1", &[], Body::None).unwrap();
        // Through a tunnel, the request line is the one a server gets, not the absolute form.
        assert_eq!(response.text, "GET /x?y=1 HTTP/1.1", "{scheme}");
        let seen = seen.lock().unwrap();
        assert_eq!(*seen, SocksRequest { version: 5, target: "upload.sharex.test".into(), port: 8772, user: Some(("user".into(), "pass".into())), user_id: String::new() }, "{scheme}");
    }
}

#[test]
fn socks5_proxy_that_refuses_the_credentials_fails_the_request() {
    let (port, seen) = socks(Some(("user", "pass")));
    let result = sharex_uploaders::http::send(&socks_job("socks5", port, "user", "wrong"), Method::Get, "http://upload.sharex.test:8772/x", &[], Body::None);
    assert!(result.is_err(), "{:?}", result.map(|r| r.status));
    assert_eq!(seen.lock().unwrap().user, Some(("user".into(), "wrong".into())));
}

#[test]
fn socks4a_proxies_get_the_host_name() {
    let (port, seen) = socks(None);
    let response = sharex_uploaders::http::send(&socks_job("socks4a", port, "", ""), Method::Post, "http://upload.sharex.test:8772/up", &[], Body::Bytes(b"x".to_vec(), None)).unwrap();
    assert_eq!(response.text, "POST /up HTTP/1.1");
    let seen = seen.lock().unwrap();
    assert_eq!((seen.version, seen.target.as_str(), seen.port), (4, "upload.sharex.test", 8772));
}

#[test]
fn socks4_proxies_get_an_address_and_no_user_id() {
    // SOCKS4 carries only an IPv4 address: the name is resolved here first (an address stays as it is).
    let (port, seen) = socks(None);
    let response = sharex_uploaders::http::send(&socks_job("socks4", port, "someone", "pw"), Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap();
    assert_eq!(response.text, "GET /x HTTP/1.1");
    let seen = seen.lock().unwrap();
    assert_eq!((seen.version, seen.target.as_str(), seen.port), (4, "192.0.2.1", 9));
    // ureq sends an empty user id; .NET sends the username (D211).
    assert_eq!(seen.user_id, "");
}

#[test]
fn socks_proxy_from_the_environment_style_url() {
    // A proxy URL with the scheme in the host and the credentials in the settings, as Automatic builds it.
    let (port, seen) = socks(None);
    let response = sharex_uploaders::http::send(&socks_job("socks5h", port, "", ""), Method::Get, "http://upload.sharex.test:8772/", &[], Body::None).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(seen.lock().unwrap().user, None);
}
