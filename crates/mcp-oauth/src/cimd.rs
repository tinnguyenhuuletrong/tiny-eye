//! OAuth Client ID Metadata Documents (draft-ietf-oauth-client-id-metadata-document-03), the
//! registration MCP prefers: the `client_id` is an `https` URL, and the document served there
//! names the client and its redirect URIs. Claude's connectors use it by default.
//!
//! Fetching a URL a stranger chose is a server-side request forgery risk, so a fetch:
//! resolves the host itself and refuses any special-use address (private, loopback, link-local,
//! …) and then connects to exactly the checked address, never through a proxy; follows no
//! redirect; reads at most 5 KiB; times out after 5 s; sends no cookies. At most 32 run at once,
//! one per network (IPv4 address or IPv6 /64), so slow servers cannot hold every slot. What went
//! wrong is logged, not shown: the page must not become a probe of other servers.
//!
//! A document is cached as its `Cache-Control` says, within 5 min – 24 h; errors are never
//! cached. An expired document is kept for a week and used when fetching it again fails or is
//! refused as busy (a transient failure does not end a known client's access).

use crate::Client;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;

const MAX_BYTES: usize = 5 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);
const FETCHES_AT_ONCE: usize = 32;
/// How long to wait for a free fetch slot before answering busy.
const SLOT_WAIT: Duration = Duration::from_secs(2);
/// An expired document still serves when a fresh fetch fails, this long.
const STALE_S: u64 = 7 * 86_400;
const MAX_CACHED: usize = 1000;
const MIN_TTL_S: u64 = 300;
const MAX_TTL_S: u64 = 86_400;
const DEFAULT_TTL_S: u64 = 3600;

/// Fetched client documents.
pub(crate) struct Documents {
    /// client_id → (client, fresh until, unix s)
    cache: Mutex<HashMap<String, (Client, u64)>>,
    fetches: tokio::sync::Semaphore,
    /// Networks with a fetch in flight.
    networks: Mutex<HashSet<String>>,
    /// Tests only: allow `http://` on a loopback host, and loopback addresses.
    loopback: bool,
}

/// Whether `client_id` names a metadata document rather than a registered client. Registered
/// ids are random base64url and never contain `://`.
pub(crate) fn is_document(client_id: &str) -> bool {
    client_id.contains("://")
}

/// Host and port of a valid client_id URL (draft §3): https, no userinfo, a path other than `/`
/// without `.`/`..` segments, no fragment, not on the issuer's own origin.
fn parse(id: &str, issuer: &str, loopback: bool) -> Result<(String, u16), String> {
    let bad = |why: &str| Err(format!("the client_id {id:?} is not a valid metadata document URL: {why}"));
    if id.len() > 2000 || id.chars().any(|c| c.is_whitespace() || c.is_control()) || id.contains('\\') {
        return bad("whitespace, control characters or a backslash");
    }
    if id.contains('#') {
        return bad("a fragment");
    }
    let (rest, default_port) = match (id.strip_prefix("https://"), id.strip_prefix("http://")) {
        (Some(r), _) => (r, 443),
        (None, Some(r)) if loopback => (r, 80),
        _ => return bad("it must be https"),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => return bad("it needs a path"),
    };
    let path_only = path.split('?').next().unwrap_or_default();
    if path_only == "/" {
        return bad("it needs a path other than /");
    }
    if path_only.split('/').any(|seg| seg == "." || seg == "..") {
        return bad("dot segments");
    }
    if authority.contains('@') {
        return bad("userinfo");
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (h, after) = v6.split_once(']').ok_or("an unclosed [")?;
            (h.to_string(), after.strip_prefix(':').map(str::parse).transpose().map_err(|_| "a bad port")?.unwrap_or(default_port))
        }
        None => match authority.split_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().map_err(|_| "a bad port")?),
            None => (authority.to_string(), default_port),
        },
    };
    if host.is_empty() {
        return bad("no host");
    }
    let host = host.to_ascii_lowercase();
    // The fetch goes to the host as the URL parser reads it; the address check uses `host`. The
    // two must be the same name, or a name the parser rewrites (`a%62`, a soft hyphen) could be
    // checked as one address and connected to as another (security #80).
    let parsed =
        reqwest::Url::parse(id).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches('[').trim_end_matches(']').to_string()));
    if parsed.as_deref() != Some(host.as_str()) {
        return bad("a host that is not in its normal form");
    }
    if !loopback && issuer_origin(issuer) == Some((host.clone(), port)) {
        return bad("it is this server's own address");
    }
    Ok((host, port))
}

/// The issuer's host (lowercase) and port.
fn issuer_origin(issuer: &str) -> Option<(String, u16)> {
    let (rest, default) = match issuer.split_once("://")? {
        ("https", r) => (r, 443),
        ("http", r) => (r, 80),
        _ => return None,
    };
    let authority = rest.split('/').next()?;
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (h, after) = v6.split_once(']')?;
            (h, after.strip_prefix(':'))
        }
        None => match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        },
    };
    Some((host.to_ascii_lowercase(), port.map_or(Some(default), |p| p.parse().ok())?))
}

/// The network an address belongs to, for one fetch at a time per network.
fn network(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

/// Not a special-use address (RFC 6890): what a client document may be fetched from.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => {
            // IPv4-mapped (::ffff:a.b.c.d) and IPv4-compatible (::a.b.c.d) addresses.
            if let Some(v4) = v6.to_ipv4() {
                return public_v4(v4);
            }
            let s = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link-local
                || (s[0] & 0xffc0) == 0xfec0 // site-local (deprecated)
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] == 0x2001 && s[1] == 0) // Teredo
                || s[0] == 0x2002 // 6to4
                || (s[0] == 0x64 && s[1] == 0xff9b) // NAT64
                || (s[0] == 0x100 && s[1] == 0 && s[2] == 0 && s[3] == 0)) // discard
        }
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // carrier-grade NAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // benchmarking
        || o[0] >= 240)
}

/// Seconds to keep a document: its `max-age`, within bounds; `no-store`/`no-cache` = the minimum.
fn ttl(cache_control: Option<&str>) -> u64 {
    let Some(cc) = cache_control else { return DEFAULT_TTL_S };
    let mut ttl = DEFAULT_TTL_S;
    for d in cc.split(',').map(|d| d.trim().to_ascii_lowercase()) {
        if d == "no-store" || d == "no-cache" {
            return MIN_TTL_S;
        }
        if let Some(n) = d.strip_prefix("max-age=").and_then(|n| n.parse::<u64>().ok()) {
            ttl = n;
        }
    }
    ttl.clamp(MIN_TTL_S, MAX_TTL_S)
}

/// The client a document describes, checked against the draft and this server's rules.
fn client(id: &str, doc: &serde_json::Value, host: &str) -> Result<Client, String> {
    if doc["client_id"].as_str() != Some(id) {
        return Err("its client_id differs from the URL it was fetched from".into());
    }
    for secret in ["client_secret", "client_secret_expires_at"] {
        if !doc[secret].is_null() {
            return Err(format!("it contains {secret}; a metadata document describes a public client"));
        }
    }
    // Only public clients (PKCE, no client authentication) are supported.
    let methods: Vec<&str> = match (&doc["token_endpoint_auth_methods_supported"], &doc["token_endpoint_auth_method"]) {
        (serde_json::Value::Array(a), _) => a.iter().filter_map(|m| m.as_str()).collect(),
        (_, serde_json::Value::String(m)) => vec![m.as_str()],
        _ => vec!["none"],
    };
    if !methods.contains(&"none") {
        return Err(format!("it authenticates with {methods:?}; this server supports only public clients (\"none\")"));
    }
    let has = |field: &str, want: &str| doc[field].as_array().is_none_or(|a| a.iter().any(|v| v.as_str() == Some(want)));
    if !has("grant_types", "authorization_code") || !has("response_types", "code") {
        return Err("it does not use the authorization code flow".into());
    }
    let uris: Vec<String> =
        doc["redirect_uris"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect()).unwrap_or_default();
    if uris.is_empty() || uris.len() > crate::MAX_REDIRECT_URIS {
        return Err("it needs 1 to 10 redirect_uris".into());
    }
    if let Some(u) = uris.iter().find(|u| !crate::redirect_uri_ok(u)) {
        return Err(format!("redirect URI not allowed: {u}"));
    }
    let name: String = doc["client_name"].as_str().unwrap_or(host).chars().take(100).collect();
    let now = crate::now_s();
    Ok(Client { name, redirect_uris: uris, created_s: now, last_used_s: now, host: Some(host.to_string()) })
}

impl Documents {
    pub(crate) fn new(loopback: bool) -> Documents {
        Documents { cache: Mutex::default(), fetches: tokio::sync::Semaphore::new(FETCHES_AT_ONCE), networks: Mutex::default(), loopback }
    }

    /// The client behind a metadata-document client_id: cached, or fetched now. The error is
    /// shown to the person signing in; the details of a failed fetch go to the log only.
    pub(crate) async fn get(&self, id: &str, issuer: &str) -> Result<Client, String> {
        let now = crate::now_s();
        let cached = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
        if let Some((c, until)) = &cached
            && *until > now
        {
            return Ok(c.clone());
        }
        let (host, port) = parse(id, issuer, self.loopback)?;
        let fetched = match tokio::time::timeout(SLOT_WAIT, self.fetches.acquire()).await {
            Ok(Ok(_permit)) => tokio::time::timeout(TIMEOUT, self.fetch(id, &host, port)).await.unwrap_or_else(|_| Err("timed out".into())),
            _ => Err("busy: every fetch slot is taken".into()),
        };
        let (client, ttl) = match fetched {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(client_id = %id, "client metadata document not usable: {e}");
                // A known client keeps working through a transient failure (or a flood).
                return match cached {
                    Some((c, until)) if until + STALE_S > now => Ok(c),
                    _ => Err(format!(
                        "The application's registration at {host} could not be loaded. Try again later, or add the connector with dynamic client registration."
                    )),
                };
            }
        };
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= MAX_CACHED {
            cache.retain(|_, (_, until)| *until + STALE_S > now);
            if cache.len() >= MAX_CACHED
                && let Some(k) = cache.iter().min_by_key(|(_, (_, until))| *until).map(|(k, _)| k.clone())
            {
                cache.remove(&k);
            }
        }
        cache.insert(id.to_string(), (client.clone(), now + ttl));
        Ok(client)
    }

    async fn fetch(&self, id: &str, host: &str, port: u16) -> Result<(Client, u64), String> {
        // Resolve once, check every address, then connect only to those (no DNS rebinding).
        let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, port)],
            Err(_) => tokio::net::lookup_host((host, port)).await.map_err(|e| format!("its host does not resolve ({e})"))?.collect(),
        };
        let allowed = |a: &SocketAddr| public(a.ip()) || (self.loopback && a.ip().is_loopback());
        if addrs.is_empty() || !addrs.iter().all(allowed) {
            return Err("its host is a private or special-use address".into());
        }
        // One fetch per network at a time: a slow server cannot take every slot.
        let net = network(addrs[0].ip());
        if !self.networks.lock().unwrap_or_else(|e| e.into_inner()).insert(net.clone()) {
            return Err(format!("busy: a fetch from {net} is already running"));
        }
        let _done = Release(&self.networks, net);
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            // A proxy would resolve the host again, past the address check.
            .no_proxy()
            .resolve_to_addrs(host, &addrs)
            .https_only(!self.loopback)
            .user_agent(concat!("mcp-oauth/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("no HTTP client ({e})"))?;
        let mut resp = http.get(id).header("Accept", "application/json").send().await.map_err(|e| format!("fetching it failed ({e})"))?;
        if resp.status() != reqwest::StatusCode::OK {
            return Err(format!("fetching it answered {} (redirects are not followed)", resp.status()));
        }
        let header = |h| resp.headers().get(h).and_then(|v| v.to_str().ok()).map(str::to_ascii_lowercase);
        let kind = header(reqwest::header::CONTENT_TYPE).unwrap_or_default();
        let essence = kind.split(';').next().unwrap_or_default().trim().to_string();
        if !(essence == "application/json" || (essence.starts_with("application/") && essence.ends_with("+json"))) {
            return Err(format!("it is served as {kind:?}, not JSON"));
        }
        let ttl = ttl(header(reqwest::header::CACHE_CONTROL).as_deref());
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| format!("reading it failed ({e})"))? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_BYTES {
                return Err(format!("it is larger than {MAX_BYTES} bytes"));
            }
        }
        let doc: serde_json::Value = serde_json::from_slice(&body).map_err(|e| format!("it is not JSON ({e})"))?;
        Ok((client(id, &doc, host)?, ttl))
    }
}

/// Frees a network's fetch slot when the fetch ends, however it ends.
struct Release<'a>(&'a Mutex<HashSet<String>>, String);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn client_id_urls() {
        let ok = |id: &str| parse(id, "https://te.example.com", false);
        assert_eq!(ok("https://claude.ai/oauth/mcp-oauth-client-metadata"), Ok(("claude.ai".into(), 443)));
        assert_eq!(ok("https://Client.Example:8443/meta.json?v=2"), Ok(("client.example".into(), 8443)));
        for bad in [
            "http://claude.ai/oauth/meta",
            "https://claude.ai",
            "https://claude.ai/",
            "https://claude.ai/a/../meta",
            "https://claude.ai/./meta",
            "https://claude.ai/meta#x",
            "https://user@claude.ai/meta",
            "https://claude.ai\\@evil/meta",
            "https:///meta",
            // The URL parser normalizes these hosts, so the checked name and the fetched one
            // would differ (security #80).
            "https://a%62.attacker.example/meta",
            "https://a\u{AD}b.attacker.example/meta",
            "https://te.example.com/clients/me",
            "https://TE.example.com/clients/me",
            "https://te.example.com:443/clients/me",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        assert!(parse("http://127.0.0.1:9/c.json", "https://te.example.com", true).is_ok(), "tests may use loopback http");
    }

    #[test]
    fn only_public_addresses_are_fetched() {
        for ip in ["93.184.216.34", "160.79.104.10", "2606:4700::6810:84e5"] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "198.18.0.1",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "::a9fe:a9fe",
            "fec0::1",
            "2001:db8::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn documents_are_checked() {
        let id = "https://claude.ai/oauth/mcp-oauth-client-metadata";
        // Claude's published document (2026-12).
        let claude = serde_json::json!({"client_id": id, "client_name": "Claude", "client_uri": "https://claude.ai",
            "redirect_uris": ["https://claude.ai/api/mcp/auth_callback"],
            "grant_types": ["authorization_code", "refresh_token", "urn:ietf:params:oauth:grant-type:jwt-bearer"],
            "response_types": ["code"], "token_endpoint_auth_method": "none"});
        let c = client(id, &claude, "claude.ai").unwrap();
        assert_eq!((c.name.as_str(), c.redirect_uris.len(), c.host.as_deref()), ("Claude", 1, Some("claude.ai")));
        let with = |k: &str, v: serde_json::Value| {
            let mut d = claude.clone();
            d[k] = v;
            client(id, &d, "claude.ai")
        };
        assert!(with("client_id", "https://evil.example/meta".into()).is_err(), "client_id must equal the URL");
        assert!(with("client_secret", "s".into()).is_err());
        assert!(with("token_endpoint_auth_method", "private_key_jwt".into()).is_err());
        assert!(with("redirect_uris", serde_json::json!(["javascript:alert(1)"])).is_err());
        assert!(with("redirect_uris", serde_json::json!([])).is_err());
        assert!(with("grant_types", serde_json::json!(["client_credentials"])).is_err());
    }

    #[test]
    fn cache_lifetimes() {
        assert_eq!(ttl(None), DEFAULT_TTL_S);
        assert_eq!(ttl(Some("public, max-age=600")), 600);
        assert_eq!(ttl(Some("max-age=5")), MIN_TTL_S);
        assert_eq!(ttl(Some("max-age=99999999")), MAX_TTL_S);
        assert_eq!(ttl(Some("no-store")), MIN_TTL_S);
    }
}
