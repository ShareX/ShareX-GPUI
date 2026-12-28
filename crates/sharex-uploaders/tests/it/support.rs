//! Helpers the integration test modules share: a local HTTP server that answers a fixed sequence of requests, a raw GET,
//! and a JSON comparison that names the first difference.

use serde_json::Value;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// A reply of the test server, sent as JSON.
pub struct Reply {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: String,
}

impl Reply {
    pub fn new(status: &'static str, body: impl Into<String>) -> Self {
        Self { status, headers: Vec::new(), body: body.into() }
    }

    pub fn ok(body: impl Into<String>) -> Self {
        Self::new("200 OK", body)
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

/// Serves one reply per connection to `listener`, in order, and records each request it read.
pub fn serve_on(listener: TcpListener, replies: Vec<Reply>) -> Arc<Mutex<Vec<String>>> {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec = recorded.clone();
    thread::spawn(move || {
        for reply in replies {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let Some(request) = read_request(&stream) else { return };
            rec.lock().unwrap().push(request);
            let mut raw = format!("HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", reply.status, reply.body.len());
            for (name, value) in reply.headers {
                raw.push_str(&format!("{name}: {value}\r\n"));
            }
            raw.push_str("\r\n");
            raw.push_str(&reply.body);
            let _ = stream.write_all(raw.as_bytes());
        }
    });
    recorded
}

/// [`serve_on`] a port of its own: the server's address and the requests.
pub fn serve(replies: Vec<Reply>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    (address, serve_on(listener, replies))
}

/// [`serve`] for `(status, body)` replies.
pub fn serve_sequence(responses: Vec<(&'static str, &'static str)>) -> (String, Arc<Mutex<Vec<String>>>) {
    serve(responses.into_iter().map(|(status, body)| Reply::new(status, body)).collect())
}

/// Answers one request with an empty `200 OK`. With the listener, for a test to see that nothing connected.
pub fn serve_once_watched() -> (String, Arc<Mutex<Vec<String>>>, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let recorded = serve_on(listener.try_clone().unwrap(), vec![Reply::ok("")]);
    (address, recorded, listener)
}

/// Sends a plain GET to `url_str` (`http://host:port/path`) and returns the whole raw response.
pub fn http_get_raw(url_str: &str) -> String {
    let rest = url_str.strip_prefix("http://").unwrap();
    let (host_port, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    let mut stream = TcpStream::connect(host_port).unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

/// The first place `b` differs from `a`, as a JSON pointer and what changed there.
fn first_difference(path: &str, a: &Value, b: &Value) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    None => return Some(format!("{path}/{k} was dropped")),
                    Some(w) => {
                        if let Some(d) = first_difference(&format!("{path}/{k}"), v, w) {
                            return Some(d);
                        }
                    }
                }
            }
            y.keys().find(|k| !x.contains_key(*k)).map(|k| format!("{path}/{k} was added"))
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Some(format!("{path} has {} items, was {}", y.len(), x.len()));
            }
            x.iter().zip(y).enumerate().find_map(|(i, (v, w))| first_difference(&format!("{path}/{i}"), v, w))
        }
        _ => (a != b).then(|| format!("{path}: {a} became {b}")),
    }
}

/// Panics with the first difference when `written` is not `original`.
pub fn assert_same(name: &str, original: &Value, written: &Value) {
    if let Some(d) = first_difference("", original, written) {
        panic!("{name} does not round trip: {d}");
    }
}

/// A Box server that takes a refresh token once, as Box does: it gives a new pair back and refuses the token it
/// took. Every connection is answered on a thread of its own, so the uploads of a batch reach the server at the same
/// time, and the refresh takes a moment, so the whole batch is waiting for it.
pub fn serve_box_rotating() -> (String, Arc<BoxServer>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = Arc::new(BoxServer::new());
    let accepted = server.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let server = accepted.clone();
            thread::spawn(move || {
                let Some(request) = read_request(&stream) else { return; };
                server.answer(&request, &mut stream);
            });
        }
    });
    (format!("http://{addr}"), server)
}

/// The Box server the tests talk to: the refresh token it takes, the access token it gives, and what it saw.
pub struct BoxServer {
    refresh_token: Mutex<String>,
    access_token: Mutex<String>,
    refreshes: Mutex<Vec<String>>,
    uploads: Mutex<Vec<String>>,
}

impl BoxServer {
    /// A server whose account has the expired access token `box-access-1` and the refresh token `box-refresh-1`.
    fn new() -> Self {
        Self {
            refresh_token: Mutex::new("box-refresh-1".to_string()),
            access_token: Mutex::new("box-access-1".to_string()),
            refreshes: Mutex::new(Vec::new()),
            uploads: Mutex::new(Vec::new()),
        }
    }

    /// The refresh tokens the server was asked for, in the order the requests came.
    pub fn refreshes(&self) -> Vec<String> {
        self.refreshes.lock().unwrap().clone()
    }

    /// The access tokens the uploads carried, in the order the requests came.
    pub fn uploads(&self) -> Vec<String> {
        self.uploads.lock().unwrap().clone()
    }

    /// Answers one request: the token endpoint, the upload endpoint, or nothing else.
    fn answer(&self, request: &str, stream: &mut TcpStream) {
        let path = request.split_whitespace().nth(1).unwrap_or("/");
        let body = request.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("");
        let (status, body) = match path {
            "/token" => self.refresh(body),
            "/api/2.0/files/content" => self.upload(request),
            _ => ("404 Not Found", "{}".to_string()),
        };
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body.as_bytes());
    }

    /// A refresh: the refresh token the account has is taken once and a new pair comes back. The token it took is
    /// refused the second time, as Box refuses it.
    fn refresh(&self, body: &str) -> (&'static str, String) {
        let asked = multipart_field(body, "refresh_token").unwrap_or_default();
        self.refreshes.lock().unwrap().push(asked.clone());
        let mut current = self.refresh_token.lock().unwrap();
        if asked != *current {
            return ("400 Bad Request", r#"{"error":"invalid_grant"}"#.to_string());
        }
        // The refresh takes a moment, as the real one does: the other uploads of the batch reach it too.
        thread::sleep(Duration::from_millis(100));
        *current = "box-refresh-2".to_string();
        *self.access_token.lock().unwrap() = "box-access-2".to_string();
        (
            "200 OK",
            r#"{"access_token":"box-access-2","refresh_token":"box-refresh-2","expires_in":3600,"token_type":"bearer"}"#.to_string(),
        )
    }

    /// An upload: it must carry the access token the server gave.
    fn upload(&self, request: &str) -> (&'static str, String) {
        let bearer = request
            .lines()
            .find_map(|line| line.strip_prefix("Authorization: Bearer "))
            .unwrap_or("")
            .trim()
            .to_string();
        self.uploads.lock().unwrap().push(bearer.clone());
        if bearer != *self.access_token.lock().unwrap() {
            return ("401 Unauthorized", r#"{"error":"unauthorized"}"#.to_string());
        }
        (
            "200 OK",
            r#"{"entries":[{"type":"file","id":"file-1","name":"a.png","parent":{"type":"folder","id":"0","name":"All Files"}}]}"#.to_string(),
        )
    }
}

/// Reads a request: the head and the body the `Content-Length` says.
fn read_request(stream: &TcpStream) -> Option<String> {
    let mut stream = stream.try_clone().ok()?;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut content_length = None;
    let mut header_end = None;
    loop {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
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
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The value of a multipart form field of a request body.
fn multipart_field(body: &str, name: &str) -> Option<String> {
    let marker = format!("name=\"{name}\"\r\n\r\n");
    let start = body.find(&marker)? + marker.len();
    let rest = &body[start..];
    let end = rest.find("\r\n").unwrap_or(rest.len());
    Some(rest[..end].to_string())
}
