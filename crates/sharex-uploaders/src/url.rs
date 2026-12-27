//! `URLHelpers`: URL encoding and building like ShareX.

const URL_CHARACTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
const PREFIXES: [&str; 6] = ["http://", "https://", "ftp://", "ftps://", "file://", "//"];

/// `URLEncode`: percent-encodes every UTF-8 byte except the unreserved characters (and `/` in paths).
pub fn url_encode(text: &str, is_path: bool) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        let c = b as char;
        if b < 128 && (URL_CHARACTERS.contains(c) || (is_path && c == '/')) {
            out.push(c);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `HelpersOptions.URLEncodeIgnoreEmoji` (on by default): whether [`url_encode_path`] keeps emoji as they are.
static URL_ENCODE_IGNORE_EMOJI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Sets `HelpersOptions.URLEncodeIgnoreEmoji` from the application settings.
pub fn set_url_encode_ignore_emoji(ignore: bool) {
    URL_ENCODE_IGNORE_EMOJI.store(ignore, std::sync::atomic::Ordering::Relaxed);
}

/// `URLEncode(text, true, HelpersOptions.URLEncodeIgnoreEmoji)`: a path for a public URL (Amazon S3, Google Cloud
/// Storage), with the emoji left as they are when `URLEncodeIgnoreEmoji` is on.
pub fn url_encode_path(text: &str) -> String {
    if URL_ENCODE_IGNORE_EMOJI.load(std::sync::atomic::Ordering::Relaxed) {
        url_encode_ignore_emoji(text, true)
    } else {
        url_encode(text, true)
    }
}

/// `URLEncodeIgnoreEmoji`: [`url_encode`], but the emoji of [`crate::emoji::EMOJIS`] are kept as they are. A
/// character outside the list is encoded whole (C# encodes each half of a surrogate pair, which gives two
/// replacement characters).
pub fn url_encode_ignore_emoji(text: &str, is_path: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let len = match crate::emoji::search_emoji(rest) {
            0 => {
                out.push_str(&url_encode(&rest[..c.len_utf8()], is_path));
                c.len_utf8()
            }
            n => {
                out.push_str(&rest[..n]);
                n
            }
        };
        rest = &rest[len..];
    }
    out
}

/// An address as .NET's `Uri` sends it where the `url` crate, which escapes spaces and non-ASCII characters itself, leaves
/// a character as it is: a `%` that starts no escape, and characters no address may have, which some servers refuse.
pub fn escape_address(address: &str) -> std::borrow::Cow<'_, str> {
    let start = address.find("://").map_or(0, |i| i + 3);
    let start = address[start..].find(['/', '?', '#']).map_or(address.len(), |i| start + i);
    let (host, rest) = address.split_at(start);
    let query = rest.find('?').unwrap_or(rest.len());
    let escape = |i: usize, b: u8| match b {
        b'%' => !rest.as_bytes().get(i + 1..i + 3).is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)),
        // In the path it is a `/`.
        b'\\' => i > query,
        _ => b"|^`{}\"<>".contains(&b),
    };
    if !rest.bytes().enumerate().any(|(i, b)| escape(i, b)) {
        return address.into();
    }
    let mut out = host.to_string();
    for (i, c) in rest.char_indices() {
        if c.is_ascii() && escape(i, c as u8) {
            out.push_str(&format!("%{:02X}", c as u8));
        } else {
            out.push(c);
        }
    }
    out.into()
}

/// `HttpUtility.UrlEncode`: spaces as `+`, lower-case hex, `-_.!*()` kept.
pub fn form_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'*' | b'(' | b')' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02x}")),
        }
    }
    out
}

/// `CreateQueryString`: `key=value` pairs (a key alone when the value is empty) joined with `&`.
pub fn query_string(args: &[(String, String)], custom_encoding: bool) -> String {
    args.iter()
        .map(|(k, v)| {
            if v.is_empty() {
                k.clone()
            } else {
                format!("{k}={}", if custom_encoding { url_encode(v, false) } else { form_encode(v) })
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

pub fn with_query(url: &str, args: &[(String, String)]) -> String {
    let query = query_string(args, false);
    if query.is_empty() {
        url.to_string()
    } else if url.contains('?') {
        format!("{url}&{query}")
    } else {
        format!("{url}?{query}")
    }
}

pub fn has_prefix(url: &str) -> bool {
    split_prefix(url).is_some()
}

/// The URL's scheme prefix, in lower case, and what follows it.
pub(crate) fn split_prefix(url: &str) -> Option<(&'static str, &str)> {
    PREFIXES.iter().find_map(|prefix| strip_prefix_ignore_ascii_case(url, prefix).map(|rest| (*prefix, rest)))
}

/// `RemovePrefixes`: the URL without its scheme.
pub(crate) fn remove_prefix(url: &str) -> &str {
    split_prefix(url).map_or(url, |(_, rest)| rest)
}

/// `s` without `prefix`, compared ignoring ASCII case. It compares bytes, so a URL with a character across the
/// prefix's length does not panic; the prefixes are ASCII, so a match ends on a character boundary.
pub(crate) fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.as_bytes().get(..prefix.len()).filter(|b| b.eq_ignore_ascii_case(prefix.as_bytes())).map(|_| &s[prefix.len()..])
}

/// The byte of an escape's two hex digits, at the start of `bytes`. `from_str_radix` alone would also take `+4`.
fn escaped_byte(bytes: &[u8]) -> Option<u8> {
    let digit = |i: usize| bytes.get(i).and_then(|b| char::from(*b).to_digit(16));
    Some((digit(0)? * 16 + digit(1)?) as u8)
}

/// `Uri.UnescapeDataString`: `%XX` escapes decoded as UTF-8; `+` stays as it is.
pub(crate) fn unescape_data_string(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = escaped_byte(&bytes[i + 1..])
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `FixPrefix`: adds `https://` when the URL has no scheme.
pub fn fix_prefix(url: &str) -> String {
    if !url.is_empty() && !has_prefix(url) { format!("https://{url}") } else { url.to_string() }
}

/// `CombineURL`.
pub fn combine(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => String::new(),
        (true, false) => b.to_string(),
        (false, true) => a.to_string(),
        _ => format!("{}/{}", a.trim_end_matches('/'), b.trim_start_matches('/')),
    }
}

/// `GetHostName`: the host in lower case without `www.`, or the URL itself when it has no scheme or no host.
pub fn host_name(url: &str) -> String {
    let Some((_, rest)) = split_prefix(url) else { return url.to_string() };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    // An IPv6 address is in brackets, with colons of its own.
    let host = match host.find(']') {
        Some(end) if host.starts_with('[') => &host[..=end],
        _ => host.split(':').next().unwrap_or(host),
    };
    if host.is_empty() {
        return url.to_string();
    }
    strip_prefix_ignore_ascii_case(host, "www.").unwrap_or(host).to_lowercase()
}

/// `RemoveQueryString`.
pub fn remove_query(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

/// The query string of a URL as pairs (`ParseQueryString`).
pub fn parse_query(url: &str) -> Vec<(String, String)> {
    let Some((_, query)) = url.split_once('?') else { return Vec::new() };
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (url_decode(k), url_decode(v)),
            None => (url_decode(p), String::new()),
        })
        .collect()
}

pub fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => match escaped_byte(&bytes[i + 1..]) {
                Some(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                None => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `JSONEncode`: a string escaped for inside JSON quotes.
pub fn json_encode(text: &str) -> String {
    let quoted = serde_json::to_string(text).unwrap_or_default();
    quoted[1..quoted.len() - 1].to_string()
}

/// `SecurityElement.Escape`.
pub fn xml_encode(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// One URL for a log line, cut to its scheme and host. The userinfo, path and query string can hold a key or token
/// (`?key=`, webhook and bot tokens in the path, `user:pass@`), and the log file ends up in bug reports. The port
/// goes too, and text that is not `scheme://…` is replaced whole.
pub fn redact_url(url: &str) -> String {
    match url.find("://") {
        Some(i) if i > 0 && url[..i].chars().all(is_scheme_char) => format!("{}://{}", &url[..i], redacted_authority(&url[i + 3..])),
        _ if url.is_empty() => String::new(),
        _ => "...".to_string(),
    }
}

/// [`redact_url`] for every `scheme://` URL in free text, such as an error message: ureq's transport errors start
/// with the full request URL. A URL ends at white space only, as a quote can be part of one.
pub fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        out.push_str(&rest[..i + 3]);
        let after = &rest[i + 3..];
        let has_scheme = rest[..i].chars().next_back().is_some_and(is_scheme_char);
        if !has_scheme {
            rest = after;
            continue;
        }
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        out.push_str(&redacted_authority(&after[..end]));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// The host of what follows `scheme://`, and `/...` when anything came after it.
fn redacted_authority(rest: &str) -> String {
    let authority_end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        // A raw `/`, `?` or `#` in a password ends the authority early (`user:p/ss@host`): show no host at all.
        None if authority.contains(':') && rest[authority_end..].contains('@') => "[redacted]",
        None => authority,
    };
    let host = if host.starts_with('[') { host.split_inclusive(']').next().unwrap_or(host) } else { host.split(':').next().unwrap_or(host) };
    if authority_end < rest.len() { format!("{host}/...") } else { host.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What .NET gives for the same addresses (`new Uri(...).AbsoluteUri`), but for what the `url` crate escapes.
    #[test]
    fn an_address_is_escaped_as_dotnet_sends_it() {
        assert_eq!(escape_address("http://h/100% sure/a%zz/%41?x=5%&y=%4#f%"), "http://h/100%25 sure/a%25zz/%41?x=5%25&y=%254#f%25");
        assert_eq!(escape_address("http://h/a|b^c`d\"e<f>{g}[h]\\i?q=|{}[]\\'"), "http://h/a%7Cb%5Ec%60d%22e%3Cf%3E%7Bg%7D[h]\\i?q=%7C%7B%7D[]%5C'");
        // The user's name and password stay as they are, and most addresses do.
        assert_eq!(escape_address("https://u:p%|@h/é"), "https://u:p%|@h/é");
        assert!(matches!(escape_address("https://example.com/a%20b?c=d"), std::borrow::Cow::Borrowed(_)));
        assert_eq!(escape_address("http://h/é%"), "http://h/é%25");
    }

    #[test]
    fn schemes_are_read_in_any_case() {
        assert_eq!(split_prefix("HTTPS://a/b"), Some(("https://", "a/b")));
        assert_eq!(remove_prefix("Http://a"), "a");
        assert_eq!(remove_prefix("a.b"), "a.b");
        assert_eq!(host_name("http://WWW.Example.com:80/x"), "example.com");
        assert_eq!(host_name("http://[::1]:8080/up"), "[::1]");
        // Without a scheme or a host, the URL itself is shown.
        assert_eq!(host_name("example.com/x"), "example.com/x");
        assert_eq!(host_name("https:///x"), "https:///x");
        assert_eq!(host_name(""), "");
    }

    #[test]
    fn redact_url_keeps_only_scheme_and_host() {
        assert_eq!(
            redact_url("https://firebasedynamiclinks.googleapis.com/v1/shortLinks?key=AIza-SECRET&fields=shortLink"),
            "https://firebasedynamiclinks.googleapis.com/..."
        );
        assert_eq!(redact_url("https://discord.com/api/webhooks/1/TOKEN"), "https://discord.com/...");
        assert_eq!(redact_url("https://discord.com\\api\\webhooks\\1\\TOKEN"), "https://discord.com/...");
        assert_eq!(redact_url("https://user:pass@example.com:8443/up"), "https://example.com/...");
        assert_eq!(redact_url("https://user:pa'ss@h.test/TOKEN"), "https://h.test/...");
        assert_eq!(redact_url("ftp://user:p/ss@host/x"), "ftp://[redacted]/...");
        assert_eq!(redact_url("http://[::1]:8080/a?k=v"), "http://[::1]/...");
        assert_eq!(redact_url("https://h.test/my folder/TOKEN"), "https://h.test/...");
        assert_eq!(redact_url("https://example.com"), "https://example.com");
        assert_eq!(redact_url("not a url?key=SECRET"), "...");
        assert_eq!(redact_url(""), "");
    }

    #[test]
    fn redact_urls_rewrites_urls_inside_error_text() {
        // ureq's transport errors start with the full request URL.
        assert_eq!(
            redact_urls("https://x.test/a?key=SECRET: Connection Failed: Connect error: refused"),
            "https://x.test/... Connection Failed: Connect error: refused"
        );
        assert_eq!(redact_urls("https://user:pa'ss@h.test/TOKEN: Connection Failed"), "https://h.test/... Connection Failed");
        assert_eq!(redact_urls("https://h.test/a'b/TOKEN"), "https://h.test/...");
        assert_eq!(redact_urls("é \"http://a.test/?t=1\" and HTTPS://b.test/p"), "é \"http://a.test/... and HTTPS://b.test/...");
        assert_eq!(redact_urls("no url here :// at all"), "no url here :// at all");
        assert_eq!(redact_urls("ends with https://"), "ends with https://");
        assert_eq!(redact_urls(""), "");
    }

    #[test]
    fn a_character_across_the_prefix_length_does_not_panic() {
        assert_eq!(host_name("例え.jp/up"), "例え.jp/up");
        assert!(!has_prefix("例え"));
        assert_eq!(fix_prefix("例え.jp"), "https://例え.jp");
        assert_eq!(host_name("HTTPS://www.例え.jp/up"), "例え.jp");
        assert_eq!(strip_prefix_ignore_ascii_case("htt€", "http://"), None);
    }

    #[test]
    fn unescape_data_string_keeps_a_cut_escape_before_a_character() {
        assert_eq!(unescape_data_string("%aé"), "%aé");
        assert_eq!(unescape_data_string("a%40b+c%"), "a@b+c%");
        // `+4` is not two hex digits.
        assert_eq!(unescape_data_string("5%+4"), "5%+4");
        assert_eq!(url_decode("5%+4%"), "5% 4%");
    }

    #[test]
    fn emoji_stay_whole_and_the_rest_is_encoded_as_url_encode_does() {
        assert_eq!(url_encode_ignore_emoji("a b/😀.png", true), "a%20b/😀.png");
        assert_eq!(url_encode_ignore_emoji("a b/😀.png", false), "a%20b%2F😀.png");
        // The longest emoji wins: the bath with a skin tone, and the variation selector of ☺️.
        assert_eq!(url_encode_ignore_emoji("🛀🏽☺️x", true), "🛀🏽☺️x");
        // Not in ShareX's list (it is commented out there): encoded byte by byte, as a whole character.
        assert_eq!(url_encode_ignore_emoji("🔏ü", true), "%F0%9F%94%8F%C3%BC");
        assert_eq!(url_encode_ignore_emoji("", true), "");
        assert_eq!(crate::emoji::search_emoji("😀x"), "😀".len());
        assert_eq!(crate::emoji::search_emoji("x😀"), 0);
    }

    #[test]
    fn encoding() {
        assert_eq!(url_encode("a b/ü", false), "a%20b%2F%C3%BC");
        assert_eq!(url_encode("a/b", true), "a/b");
        assert_eq!(form_encode("a b/c"), "a+b%2fc");
        assert_eq!(with_query("https://x.com/a", &[("k".into(), "v w".into()), ("f".into(), String::new())]), "https://x.com/a?k=v+w&f");
        assert_eq!(host_name("https://www.example.com:8080/path?q"), "example.com");
        assert_eq!(combine("https://a.com/", "/b.png"), "https://a.com/b.png");
        // `CombineURL` trims every boundary slash (`TrimEnd('/')`/`TrimStart('/')`), not just one.
        assert_eq!(combine("https://a.com//", "//b.png"), "https://a.com/b.png");
        assert_eq!(combine("https://a.com///", "b.png"), "https://a.com/b.png");
        assert_eq!(combine("https://a.com", "///b.png"), "https://a.com/b.png");
        assert_eq!(url_decode("a%20b+c"), "a b c");
        assert_eq!(parse_query("https://x/y?a=1&b"), vec![("a".into(), "1".into()), ("b".into(), String::new())]);
        assert_eq!(json_encode("a\"b"), "a\\\"b");
    }
}
