//! The system proxy the automatic proxy method reads after the environment variables, as .NET's
//! `SocketsHttpHandler` does for the C# app (`HttpWindowsProxy` on Windows): the user's Internet
//! Options settings, read by `sys::system_proxy`. This module is the platform-free part, the parsing
//! of those settings' strings and the choice of a proxy for one request, so it is tested everywhere.

/// The user's Internet Options proxy settings (`WinHttpGetIEProxyConfigForCurrentUser`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InternetProxyConfig {
    /// "Automatically detect settings" (WPAD).
    pub auto_detect: bool,
    /// "Use setup script": the PAC script's URL.
    pub auto_config_url: Option<String>,
    /// The manual proxy list: `host:port`, or per scheme as `http=host:port;https=host:port`.
    pub proxy: Option<String>,
    /// The manual bypass list: hosts with `*` wildcards, and `<local>`, separated by `;`.
    pub bypass: Option<String>,
}

impl InternetProxyConfig {
    /// `WinInetProxyHelper.AutoSettingsUsed`: auto-detect or a setup script.
    pub fn auto_settings_used(&self) -> bool {
        self.auto_detect || self.auto_config_url.as_deref().is_some_and(|u| !u.is_empty())
    }

    /// The manual proxy for `target` (`HttpWindowsProxy.GetProxy` once auto settings gave
    /// nothing): none when the manual settings are off or bypass the target, else
    /// `http://host:port` for the target's scheme.
    pub fn manual_proxy_for(&self, target: &str) -> Option<String> {
        let proxy = self.proxy.as_deref().filter(|p| !p.trim().is_empty())?;
        let (host, port, https) = target_parts(target);
        let (entries, local) = parse_bypass_list(self.bypass.as_deref().unwrap_or(""));
        // `<local>`: a host name without a dot, or a loopback address, goes direct.
        if local && (!host.contains('.') && host.parse::<std::net::Ipv6Addr>().is_err() || is_loopback(&host)) {
            return None;
        }
        if bypassed(&entries, &host, port) {
            return None;
        }
        let (insecure, secure) = parse_proxy_list(proxy);
        if https { secure } else { insecure }
    }
}

/// `HttpWindowsProxy.ParseProxyConfig`: a proxy list as Internet Options and WinHTTP write it,
/// entries separated by `;` or spaces. `http=` and `https=` entries name the proxy for that scheme
/// (others, such as `socks=`, are not used for HTTP); an entry without a scheme is the proxy for
/// both. The first proxy for a scheme wins, as a failover list is tried in order. Each comes back as
/// `http://host:port`, port 80 when the entry has none (`GetUriFromString`).
pub fn parse_proxy_list(value: &str) -> (Option<String>, Option<String>) {
    let (mut insecure, mut secure) = (None, None);
    for entry in value.split([';', ' ', '\t', '\r', '\n']).map(str::trim).filter(|e| !e.is_empty()) {
        let (scheme, address) = match entry.split_once('=') {
            Some((scheme, address)) => (Some(scheme.trim().to_ascii_lowercase()), address.trim()),
            None => (None, entry),
        };
        let Some(uri) = proxy_uri(address) else { continue };
        match scheme.as_deref() {
            Some("http") => insecure = insecure.or(Some(uri)),
            Some("https") => secure = secure.or(Some(uri)),
            Some(_) => {}
            None => {
                insecure = insecure.or_else(|| Some(uri.clone()));
                secure = secure.or(Some(uri));
            }
        }
    }
    (insecure, secure)
}

/// `GetUriFromString`: `host[:port]`, an `http://` prefix dropped, as an `http://` proxy URL.
fn proxy_uri(address: &str) -> Option<String> {
    let address = address.trim();
    let address = crate::url::strip_prefix_ignore_ascii_case(address, "http://").unwrap_or(address);
    let address = address.trim_end_matches('/');
    if address.is_empty() || address.contains(['/', '@', ' ']) {
        return None;
    }
    let has_port = match address.strip_prefix('[') {
        Some(inner) => inner.split_once(']').is_some_and(|(_, after)| after.starts_with(':')),
        None => address.contains(':'),
    };
    if has_port {
        let port = address.rsplit_once(':').map(|(_, p)| p)?;
        port.parse::<u16>().ok().filter(|&p| p != 0)?;
        Some(format!("http://{address}"))
    } else {
        Some(format!("http://{address}:80"))
    }
}

/// The bypass list (`HttpWindowsProxy`'s constructor): entries separated by `;`, each without
/// leading spaces, an `http://` or `https://` prefix or IPv6 brackets; `<local>` turns on the
/// local bypass instead of being an entry.
pub fn parse_bypass_list(value: &str) -> (Vec<String>, bool) {
    let mut local = false;
    let mut entries = Vec::new();
    for raw in value.split(';') {
        let mut entry = raw.trim_start();
        for prefix in ["http://", "https://"] {
            if let Some(rest) = crate::url::strip_prefix_ignore_ascii_case(entry, prefix) {
                entry = rest;
            }
        }
        let entry = entry.strip_prefix('[').unwrap_or(entry);
        // The entry ends at a space or a closing bracket; what follows is skipped.
        let entry = entry.split([' ', ']']).next().unwrap_or("");
        if entry.is_empty() {
            continue;
        }
        if entry.eq_ignore_ascii_case("<local>") {
            local = true;
        } else {
            entries.push(entry.to_ascii_lowercase());
        }
    }
    (entries, local)
}

/// `IsMatchInBypassList`: an entry matches the host, or `host:port`, with `*` matching any run of
/// characters, ignoring case.
pub fn bypassed(entries: &[String], host: &str, port: u16) -> bool {
    let host = host.to_ascii_lowercase();
    let host_port = format!("{host}:{port}");
    entries.iter().any(|e| star_match(e, &host) || star_match(e, &host_port))
}

/// `SimpleRegex.IsMatchWithStarWildcard`: `pattern` matches all of `text`, `*` standing for any
/// run of characters.
fn star_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] != b'*' && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// A request URL's host (lower case, no brackets), port (the scheme's default when it names none)
/// and whether it is HTTPS.
fn target_parts(target: &str) -> (String, u16, bool) {
    let (scheme, rest) = target.split_once("://").unwrap_or(("http", target));
    let https = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("wss");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = match authority.strip_prefix('[') {
        Some(inner) => {
            let (host, after) = inner.split_once(']').unwrap_or((inner, ""));
            (host, after.strip_prefix(':').and_then(|p| p.parse().ok()))
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (host, port.parse().ok()),
            None => (authority, None),
        },
    };
    (host.to_ascii_lowercase(), port.unwrap_or(if https { 443 } else { 80 }), https)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    #[test]
    fn proxy_lists_name_a_proxy_per_scheme() {
        assert_eq!(parse_proxy_list("proxy.corp:8080"), (s("http://proxy.corp:8080"), s("http://proxy.corp:8080")));
        assert_eq!(parse_proxy_list("http=a:1;https=b:2"), (s("http://a:1"), s("http://b:2")));
        assert_eq!(parse_proxy_list("https=b:2"), (None, s("http://b:2")));
        // `socks=` is not an HTTP proxy; the first proxy for a scheme wins.
        assert_eq!(parse_proxy_list("socks=s:1080 http=a:1 http=c:3"), (s("http://a:1"), None));
        assert_eq!(parse_proxy_list("p1:80;p2:80"), (s("http://p1:80"), s("http://p1:80")));
        // No port is 80, an `http://` prefix is dropped, a bad port is skipped.
        assert_eq!(parse_proxy_list("http://proxy"), (s("http://proxy:80"), s("http://proxy:80")));
        assert_eq!(parse_proxy_list("bad:99999;[::1]:3128"), (s("http://[::1]:3128"), s("http://[::1]:3128")));
        assert_eq!(parse_proxy_list(""), (None, None));
    }

    #[test]
    fn bypass_lists_take_wildcards_and_local() {
        let (entries, local) = parse_bypass_list("*.corp.example; http://Intranet ;[fe80::1];<local>;;10.*");
        assert!(local);
        assert_eq!(entries, ["*.corp.example", "intranet", "fe80::1", "10.*"]);
        assert!(bypassed(&entries, "files.corp.example", 443));
        assert!(!bypassed(&entries, "corp.example", 443));
        assert!(bypassed(&entries, "INTRANET", 80));
        assert!(bypassed(&entries, "10.1.2.3", 80));
        assert!(!bypassed(&entries, "110.1.2.3", 80));
        assert!(bypassed(&["example.com:8080".to_string()], "example.com", 8080));
        assert!(!bypassed(&["example.com:8080".to_string()], "example.com", 443));
    }

    #[test]
    fn manual_settings_pick_the_targets_proxy() {
        let config = InternetProxyConfig { proxy: s("http=a:1;https=b:2"), bypass: s("*.local.test;<local>"), ..Default::default() };
        assert!(!config.auto_settings_used());
        assert_eq!(config.manual_proxy_for("https://api.example.com/upload").as_deref(), Some("http://b:2"));
        assert_eq!(config.manual_proxy_for("http://api.example.com/upload").as_deref(), Some("http://a:1"));
        assert_eq!(config.manual_proxy_for("https://x.local.test/"), None);
        // `<local>`: dotless names and loopback addresses.
        assert_eq!(config.manual_proxy_for("http://intranet/"), None);
        assert_eq!(config.manual_proxy_for("http://127.0.0.1:8080/"), None);
        assert_eq!(config.manual_proxy_for("http://[::1]/"), None);
        // Without `<local>`, a dotless name takes the proxy.
        let plain = InternetProxyConfig { proxy: s("p:3128"), ..Default::default() };
        assert_eq!(plain.manual_proxy_for("http://intranet/").as_deref(), Some("http://p:3128"));
        assert_eq!(InternetProxyConfig::default().manual_proxy_for("http://example.com/"), None);
        let auto = InternetProxyConfig { auto_detect: true, ..Default::default() };
        assert!(auto.auto_settings_used());
    }
}
