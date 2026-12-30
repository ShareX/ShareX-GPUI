//! The FTP, FTPS and SFTP account (`FTPAccount.cs`): the settings that `UploadersConfig.FTPAccountList` stores, and how
//! the remote path and the URL of an uploaded file are built from them.
//!
//! The account serializes with the C# field names and order, keeps fields this port does not know in `other`, and
//! never prints its password or key passphrase (R008 §3.9: they are sealed out of instance settings by
//! `instance_secrets`, which lists `Password` and `Passphrase` in `SECRET_KEYS`).

use crate::url;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use sharex_core::name_parser::{NameParser, NameParserType};
use sharex_core::named_enum;
use sharex_l10n::{tr, uploaders as s};

named_enum! {
    /// `FTPProtocol`.
    pub enum FtpProtocol { FTP, FTPS, SFTP }
}

named_enum! {
    /// `BrowserProtocol`: the scheme of the URL a browser opens (`GetDescription()` is `"http://"`, ...).
    #[allow(non_camel_case_types)]
    pub enum BrowserProtocol { http, https, ftp, ftps, file, sftp }
}

impl BrowserProtocol {
    /// The scheme without `://`.
    pub fn scheme(self) -> &'static str {
        self.name()
    }
}

named_enum! {
    /// `FTPSEncryption`: explicit is TLS after `AUTH TLS` on the control port, implicit is TLS from the first byte
    /// (port 990).
    pub enum FtpsEncryption { Explicit, Implicit }
}

/// Reads `null` as the field's default, as a C# property keeps the constructor's value when the file has no value.
fn null_as_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A `null` port reads as the constructor's 21.
fn null_port<'de, D: Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
    Ok(Option::<i32>::deserialize(d)?.unwrap_or(21))
}

/// A `null` reads as the constructor's `true`.
fn null_auto_add<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(Option::<bool>::deserialize(d)?.unwrap_or(true))
}

/// `FTPAccount`.
///
/// `Username`, `Password`, `Keypath` and `Passphrase` are `null` in C# until set, so they are options. The get-only
/// `FTPAddress`, `PreviewFtpPath` and `PreviewHttpPath` that C# writes are kept as they were in `other` (C# ignores
/// them when it reads) and are never written for a new account.
#[derive(Clone, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FtpAccount {
    /// `null` in a file stays `null` (and reads as empty); a missing key is the constructor's "New account".
    pub name: Option<String>,
    #[serde(deserialize_with = "null_as_default")]
    pub protocol: FtpProtocol,
    pub host: Option<String>,
    #[serde(deserialize_with = "null_port")]
    pub port: i32,
    pub username: Option<String>,
    /// A secret: never in a settings file of this port's instances, never in a log or an error.
    pub password: Option<String>,
    /// `true` is active mode, `false` is passive.
    #[serde(deserialize_with = "null_as_default")]
    pub is_active: bool,
    pub sub_folder_path: Option<String>,
    #[serde(deserialize_with = "null_as_default")]
    pub browser_protocol: BrowserProtocol,
    pub http_home_path: Option<String>,
    #[serde(deserialize_with = "null_auto_add")]
    pub http_home_path_auto_add_sub_folder_path: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub http_home_path_no_extension: bool,
    #[serde(rename = "FTPSEncryption", deserialize_with = "null_as_default")]
    pub ftps_encryption: FtpsEncryption,
    /// A certificate file (PEM or DER). C# loads it as a client certificate; this port trusts it as an additional
    /// server certificate or authority (D020), so a self-signed server is pinned without turning validation off.
    #[serde(rename = "FTPSCertificateLocation")]
    pub ftps_certificate_location: Option<String>,
    /// Not in C#: accept any server certificate, as C# does when no certificate file is set. Off by default and only
    /// written when on.
    #[serde(rename = "FTPSAcceptInvalidCertificate", deserialize_with = "null_as_default")]
    pub ftps_accept_invalid_certificate: bool,
    /// The private key file of a key login (SFTP).
    pub keypath: Option<String>,
    /// The passphrase of the key: a secret.
    pub passphrase: Option<String>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Default for FtpAccount {
    /// The constructor of `FTPAccount`.
    fn default() -> Self {
        Self {
            name: Some("New account".into()),
            protocol: FtpProtocol::FTP,
            host: Some(String::new()),
            port: 21,
            username: None,
            password: None,
            is_active: false,
            sub_folder_path: Some(String::new()),
            browser_protocol: BrowserProtocol::http,
            http_home_path: Some(String::new()),
            http_home_path_auto_add_sub_folder_path: true,
            http_home_path_no_extension: false,
            ftps_encryption: FtpsEncryption::Explicit,
            ftps_certificate_location: Some(String::new()),
            ftps_accept_invalid_certificate: false,
            keypath: None,
            passphrase: None,
            other: Map::new(),
        }
    }
}

impl std::fmt::Debug for FtpAccount {
    /// Without the password and the passphrase.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set = |o: &Option<String>| if o.as_deref().is_some_and(|s| !s.is_empty()) { "<set>" } else { "<none>" };
        f.debug_struct("FtpAccount")
            .field("name", &self.name())
            .field("protocol", &self.protocol)
            .field("host", &self.host())
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &set(&self.password))
            .field("keypath", &self.keypath)
            .field("passphrase", &set(&self.passphrase))
            .finish_non_exhaustive()
    }
}

/// An error building the URL (`UriBuilder` would throw).
pub type UrlError = String;

/// The key order of `FTPAccount`'s public properties, as Newtonsoft writes them: the get-only `FTPAddress`,
/// `PreviewFtpPath` and `PreviewHttpPath` sit between `HttpHomePathNoExtension` and `FTPSEncryption`.
impl Serialize for FtpAccount {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("Name", &self.name)?;
        m.serialize_entry("Protocol", &self.protocol)?;
        m.serialize_entry("Host", &self.host)?;
        m.serialize_entry("Port", &self.port)?;
        m.serialize_entry("Username", &self.username)?;
        m.serialize_entry("Password", &self.password)?;
        m.serialize_entry("IsActive", &self.is_active)?;
        m.serialize_entry("SubFolderPath", &self.sub_folder_path)?;
        m.serialize_entry("BrowserProtocol", &self.browser_protocol)?;
        m.serialize_entry("HttpHomePath", &self.http_home_path)?;
        m.serialize_entry("HttpHomePathAutoAddSubFolderPath", &self.http_home_path_auto_add_sub_folder_path)?;
        m.serialize_entry("HttpHomePathNoExtension", &self.http_home_path_no_extension)?;
        const DERIVED: [&str; 3] = ["FTPAddress", "PreviewFtpPath", "PreviewHttpPath"];
        for k in DERIVED {
            if let Some(v) = self.other.get(k) {
                m.serialize_entry(k, v)?;
            }
        }
        m.serialize_entry("FTPSEncryption", &self.ftps_encryption)?;
        m.serialize_entry("FTPSCertificateLocation", &self.ftps_certificate_location)?;
        if self.ftps_accept_invalid_certificate {
            m.serialize_entry("FTPSAcceptInvalidCertificate", &true)?;
        }
        m.serialize_entry("Keypath", &self.keypath)?;
        m.serialize_entry("Passphrase", &self.passphrase)?;
        for (k, v) in &self.other {
            if !DERIVED.contains(&k.as_str()) {
                m.serialize_entry(k, v)?;
            }
        }
        m.end()
    }
}

impl FtpAccount {
    /// The name, empty when the file holds `null`.
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or("")
    }
    pub fn host(&self) -> &str {
        self.host.as_deref().unwrap_or("")
    }
    pub fn sub_folder(&self) -> &str {
        self.sub_folder_path.as_deref().unwrap_or("")
    }
    pub fn http_home(&self) -> &str {
        self.http_home_path.as_deref().unwrap_or("")
    }
    pub fn certificate_location(&self) -> &str {
        self.ftps_certificate_location.as_deref().unwrap_or("")
    }

    /// `ToString`.
    pub fn display_name(&self) -> String {
        format!("{} ({}:{})", self.name(), self.host(), self.port)
    }

    /// `FTPAddress`: `protocol://host:port`, empty without a host.
    pub fn ftp_address(&self) -> String {
        if self.host().is_empty() {
            return String::new();
        }
        let scheme = match self.protocol {
            FtpProtocol::FTP => "ftp://",
            FtpProtocol::FTPS => "ftps://",
            FtpProtocol::SFTP => "sftp://",
        };
        format!("{scheme}{}:{}", self.host(), self.port)
    }

    /// `GetSubFolderPath`: the sub folder with `%host` and the name parser applied, joined with `file_name`.
    pub fn sub_folder_path(&self, file_name: Option<&str>, kind: NameParserType) -> String {
        let path = NameParser::parse_with(kind, &self.sub_folder().replace("%host", self.host()));
        url::combine(&path, file_name.unwrap_or(""))
    }

    /// `GetHttpHomePath`: `%host`, the name parser (URL) and the custom uploader syntax applied.
    pub fn http_home_path(&self) -> String {
        let home = NameParser::parse_with(NameParserType::Url, &self.http_home().replace("%host", self.host()));
        let parser = crate::custom::syntax::Parser::default();
        parser.parse(&home).unwrap_or(home)
    }

    /// `GetUriPath`: the URL of `file_name` in `sub_folder` (the account's own sub folder when `None`), built the way
    /// `System.UriBuilder` does, bugs included (see the tests: a scheme typed into the home path becomes the host).
    pub fn uri_path(&self, file_name: &str, sub_folder: Option<&str>) -> Result<String, UrlError> {
        if self.host().is_empty() {
            return Ok(String::new());
        }
        let file_name = if self.http_home_path_no_extension { file_stem(file_name) } else { file_name.to_string() };
        let file_name = url::url_encode(&file_name, false);
        let sub_folder = match sub_folder {
            Some(s) => s.to_string(),
            None => self.sub_folder_path(None, NameParserType::Url),
        };
        let home = self.http_home_path();
        let mut b = UriBuilder::default();
        if home.is_empty() {
            let mut address = self.host().to_string();
            if let Some(rest) = address.strip_prefix("ftp.") {
                address = rest.to_string();
            }
            if self.http_home_path_auto_add_sub_folder_path {
                address = url::combine(&address, &sub_folder);
            }
            address = url::combine(&address, &file_name);
            b = UriBuilder::parse(&address);
            // Since the home path is not set, the port `UriBuilder` assumed from "http" is erased.
            b.port = -1;
        } else {
            // Host, port, path and query of the home path.
            let first_slash = home.find('/');
            let http_home = first_slash.map_or(home.as_str(), |i| &home[..i]);
            // A colon inside the brackets of an IPv6 address is not a port's.
            let port_at = http_home.rfind(':').filter(|i| !http_home[*i..].contains(']'));
            let host = port_at.map_or(http_home, |i| &http_home[..i]);
            let path_and_query = first_slash.map_or("", |i| &home[i + 1..]);
            let query_at = path_and_query.rfind('?');
            let dir = query_at.map_or(path_and_query, |i| &path_and_query[..i]);
            let query = query_at.map_or("", |i| &path_and_query[i + 1..]);
            b.host = host.to_string();
            b.set_path(dir);
            b.set_query(query);
            if let Some(i) = port_at {
                // `int.TryParse` leaves 0 on a failure.
                b.port = http_home[i + 1..].parse().unwrap_or(0);
            }
            if b.query.ends_with('=') {
                // Setting `Query` prepends "?", which is trimmed first.
                let q = &b.query[1..];
                let q = if self.http_home_path_auto_add_sub_folder_path {
                    url::combine(&url::combine(q, &sub_folder), &file_name)
                } else {
                    format!("{q}{file_name}")
                };
                b.set_query(&q);
            } else {
                if self.http_home_path_auto_add_sub_folder_path {
                    let p = url::combine(&b.path, &sub_folder);
                    b.set_path(&p);
                }
                let p = url::combine(&b.path, &file_name);
                b.set_path(&p);
            }
        }
        b.scheme = self.browser_protocol.scheme().to_string();
        b.to_uri_string()
    }

    /// Whether the account can open a connection (`UploadersConfigValidator.IsValidRemoteStorageAccount`): a host, and
    /// for FTP and FTPS a port, for SFTP a user name and a password or key file.
    pub fn is_valid(&self) -> bool {
        if self.host().trim().is_empty() {
            return false;
        }
        match self.protocol {
            FtpProtocol::FTP | FtpProtocol::FTPS => self.port > 0,
            FtpProtocol::SFTP => !blank(&self.username) && (!blank(&self.password) || !blank(&self.keypath)),
        }
    }
}

fn blank(o: &Option<String>) -> bool {
    o.as_deref().is_none_or(|s| s.trim().is_empty())
}

/// `Path.GetFileNameWithoutExtension`.
fn file_stem(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match base.rfind('.') {
        Some(i) => base[..i].to_string(),
        None => base.to_string(),
    }
}

/// What `System.UriBuilder` keeps and writes: the scheme, host, port (`-1` is none), path and query (with its `?`).
/// Its `ToString` always writes a port that is set, and puts a `/` before a path that has none.
#[derive(Clone, Debug)]
struct UriBuilder {
    scheme: String,
    host: String,
    port: i32,
    path: String,
    query: String,
}

impl Default for UriBuilder {
    fn default() -> Self {
        Self { scheme: "http".into(), host: String::new(), port: -1, path: "/".into(), query: String::new() }
    }
}

impl UriBuilder {
    /// `new UriBuilder(string)`: a string without a scheme gets `http://`.
    fn parse(text: &str) -> Self {
        let rest = match text.find("://") {
            Some(i) => &text[i + 3..],
            None => text,
        };
        let (authority, path_and_query) = match rest.find(['/', '?']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        // A colon inside the brackets of an IPv6 address is not a port's.
        let (host, port) = match authority.rfind(':').filter(|i| !authority[*i..].contains(']')) {
            Some(i) => (&authority[..i], authority[i + 1..].parse().unwrap_or(-1)),
            None => (authority, -1),
        };
        let mut b = Self { host: host.to_string(), port, ..Self::default() };
        let (path, query) = match path_and_query.find('?') {
            Some(i) => (&path_and_query[..i], &path_and_query[i + 1..]),
            None => (path_and_query, ""),
        };
        b.set_path(path);
        b.set_query(query);
        b
    }

    /// The `Path` setter: empty becomes `/`, backslashes become `/`, characters a URI cannot hold are escaped (an
    /// existing `%XX` is kept).
    fn set_path(&mut self, value: &str) {
        let value = if value.is_empty() { "/" } else { value };
        self.path = escape_uri(&value.replace('\\', "/"));
    }

    /// The `Query` setter prepends `?` to a value that is not empty.
    fn set_query(&mut self, value: &str) {
        self.query = if value.is_empty() { String::new() } else { format!("?{value}") };
    }

    /// `Uri.OriginalString` of the builder's `Uri`: the string `ToString` builds, which `new Uri` must accept (a host
    /// is needed).
    fn to_uri_string(&self) -> Result<String, UrlError> {
        if self.host.is_empty() || self.host.contains(|c: char| c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#' | '@')) {
            return Err(tr(s::RemoteTransfer_Url_host_invalid).replace("{1}", tr(s::DestinationSettings_Field_Http_Home_Path)).replace("{0}", &self.host));
        }
        let port = if self.port == -1 { String::new() } else { format!(":{}", self.port) };
        let path = if self.path.starts_with('/') { self.path.clone() } else { format!("/{}", self.path) };
        Ok(format!("{}://{}{}{}{}", self.scheme, self.host, port, path, self.query))
    }
}

/// What `UriBuilder.Path` escapes: space, control characters, non-ASCII, `"<>\^`{|}`, `?` and `#`, and a `%` that is not
/// followed by two hex digits. A valid `%XX` and the other reserved characters stay.
fn escape_uri(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    for (i, &b) in bytes.iter().enumerate() {
        let valid_percent = b == b'%' && bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit);
        let keep = valid_percent || (b > 0x20 && b < 0x7F && !matches!(b, b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}' | b'?' | b'#' | b'%'));
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `URLHelpers.GetDirectoryPath`: the path up to its last `/`.
pub fn directory_path(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[..i],
        None => path,
    }
}

/// `URLHelpers.GetPaths`: every directory a path passes through, shortest first (`a/b/c` gives `a`, `a/b`, `a/b/c`;
/// `/a/b` gives `/a`, `/a/b`).
pub fn directory_prefixes(path: &str) -> Vec<String> {
    let chars: Vec<char> = path.chars().collect();
    let mut out = Vec::new();
    for (i, c) in chars.iter().enumerate() {
        if *c == '/' {
            let current: String = chars[..i].iter().collect();
            if !current.is_empty() {
                out.push(current);
            }
        } else if i == chars.len() - 1 {
            out.push(path.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(host: &str, home: &str, sub: &str) -> FtpAccount {
        FtpAccount { host: Some(host.into()), http_home_path: Some(home.into()), sub_folder_path: Some(sub.into()), ..Default::default() }
    }

    #[test]
    fn the_constructor_defaults_apply_to_a_file_with_only_some_keys() {
        let a: FtpAccount = serde_json::from_str(r#"{"Host":"example.com"}"#).unwrap();
        assert_eq!(a.name(), "New account");
        assert_eq!(a.port, 21);
        assert!(a.http_home_path_auto_add_sub_folder_path, "the constructor sets it, whatever DefaultValue says");
        assert_eq!(a.browser_protocol, BrowserProtocol::http);
        assert_eq!(a.ftps_encryption, FtpsEncryption::Explicit);
    }

    #[test]
    fn urls_without_a_home_path_use_the_host_without_ftp_dot() {
        let a = account("ftp.example.com", "", "shots");
        assert_eq!(a.uri_path("a b.png", Some("shots")).unwrap(), "http://example.com/shots/a%20b.png");
        let mut b = a;
        b.http_home_path_auto_add_sub_folder_path = false;
        assert_eq!(b.uri_path("a.png", Some("shots")).unwrap(), "http://example.com/a.png");
        b.browser_protocol = BrowserProtocol::https;
        assert_eq!(b.uri_path("a.png", Some("")).unwrap(), "https://example.com/a.png");
    }

    #[test]
    fn an_ipv6_host_keeps_its_last_group() {
        let a = account("[2001:db8::1]", "", "");
        assert_eq!(a.uri_path("a.png", Some("")).unwrap(), "http://[2001:db8::1]/a.png");
        let b = account("[2001:db8::1]:2121", "", "");
        assert_eq!(b.uri_path("a.png", Some("")).unwrap(), "http://[2001:db8::1]/a.png");
    }

    #[test]
    fn urls_with_a_home_path_keep_its_port_and_add_the_sub_folder() {
        let a = account("ftp.example.com", "files.example.com:8080/pub", "shots");
        assert_eq!(a.uri_path("a.png", Some("shots")).unwrap(), "http://files.example.com:8080/pub/shots/a.png");
        let mut b = a;
        b.http_home_path_auto_add_sub_folder_path = false;
        assert_eq!(b.uri_path("a.png", Some("shots")).unwrap(), "http://files.example.com:8080/pub/a.png");
        // No directory: the path starts at the root.
        let c = account("h", "cdn.example.com", "x/y");
        assert_eq!(c.uri_path("a.png", Some("x/y")).unwrap(), "http://cdn.example.com/x/y/a.png");
    }

    #[test]
    fn a_home_path_query_that_ends_with_equals_takes_the_path_as_its_value() {
        let a = account("h", "example.com/view?file=", "shots");
        assert_eq!(a.uri_path("a.png", Some("shots")).unwrap(), "http://example.com/view?file=/shots/a.png");
        let mut b = a;
        b.http_home_path_auto_add_sub_folder_path = false;
        assert_eq!(b.uri_path("a.png", Some("shots")).unwrap(), "http://example.com/view?file=a.png");
        // A query that does not end with "=" stays where it is and the path grows before it.
        let c = account("h", "example.com/view?x=1", "s");
        assert_eq!(c.uri_path("a.png", Some("s")).unwrap(), "http://example.com/view/s/a.png?x=1");
    }

    #[test]
    fn no_extension_drops_it_before_encoding() {
        let mut a = account("example.com", "", "");
        a.http_home_path_no_extension = true;
        assert_eq!(a.uri_path("my shot.png", Some("")).unwrap(), "http://example.com/my%20shot");
    }

    #[test]
    fn a_scheme_typed_into_the_home_path_becomes_the_host_as_it_does_in_csharp() {
        // Legacy bug, pinned (spec-gap): "https://x.com/p" is split at its first "/", so the host is "https" and the
        // port text is empty: `int.TryParse` leaves 0, which `UriBuilder` writes, so the URL cannot be reached.
        let a = account("h", "https://x.com/p", "");
        assert_eq!(a.uri_path("a.png", Some("")).unwrap(), "http://https:0/x.com/p/a.png");
    }

    #[test]
    fn path_characters_a_uri_cannot_hold_are_escaped_as_uribuilder_does() {
        let a = account("example.com", "cdn.example.com", "shots#1/a?b");
        assert_eq!(a.uri_path("a.png", Some("shots#1/a?b")).unwrap(), "http://cdn.example.com/shots%231/a%3Fb/a.png");
        // Without a home path the URL starts as a string, where `?` begins the query as it does in `new UriBuilder(string)`.
        let c = account("example.com", "", "shots#1");
        assert_eq!(c.uri_path("a.png", Some("shots#1")).unwrap(), "http://example.com/shots%231/a.png");
        // An existing escape stays, a lone percent is escaped.
        let b = account("example.com", "", "");
        assert_eq!(b.uri_path("a.png", Some("100%25/50%")).unwrap(), "http://example.com/100%25/50%25/a.png");
    }

    #[test]
    fn a_home_path_without_a_host_cannot_make_a_url() {
        let a = account("h", "/files", "");
        assert!(a.uri_path("a.png", Some("")).is_err());
    }

    #[test]
    fn the_ftp_address_follows_the_protocol() {
        let mut a = account("example.com", "", "up");
        assert_eq!(a.ftp_address(), "ftp://example.com:21");
        a.protocol = FtpProtocol::SFTP;
        a.port = 22;
        assert_eq!(a.ftp_address(), "sftp://example.com:22");
        assert_eq!(account("", "", "").ftp_address(), "");
        assert_eq!(FtpAccount { host: None, ..Default::default() }.ftp_address(), "");
    }

    #[test]
    fn directories_are_created_from_the_root_down() {
        assert_eq!(directory_prefixes("a/b/c"), ["a", "a/b", "a/b/c"]);
        assert_eq!(directory_prefixes("/a/b"), ["/a", "/a/b"]);
        assert_eq!(directory_prefixes("a/b/"), ["a", "a/b"]);
        assert!(directory_prefixes("").is_empty());
        assert_eq!(directory_path("a/b/c.png"), "a/b");
        assert_eq!(directory_path("c.png"), "c.png");
    }

    #[test]
    fn validity_follows_the_remote_storage_check() {
        let mut a = account("example.com", "", "");
        assert!(a.is_valid());
        a.port = 0;
        assert!(!a.is_valid());
        a.port = 21;
        a.host = None;
        assert!(!a.is_valid());
        a.host = Some("example.com".into());
        a.protocol = FtpProtocol::SFTP;
        a.port = 22;
        assert!(!a.is_valid());
        a.username = Some("u".into());
        a.password = Some("p".into());
        assert!(a.is_valid());
    }

    #[test]
    fn debug_never_shows_the_password_or_the_passphrase() {
        let a = FtpAccount { password: Some("hunter2-secret".into()), passphrase: Some("pass-phrase-secret".into()), ..Default::default() };
        let text = format!("{a:?}");
        assert!(!text.contains("hunter2") && !text.contains("pass-phrase-secret"), "{text}");
    }
}
