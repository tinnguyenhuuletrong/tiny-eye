//! OAuth 2.1 for an MCP server on axum, as the MCP authorization specification asks, so remote
//! clients (Claude and ChatGPT connectors, Claude Code, the MCP Inspector) can connect:
//!
//! - discovery: protected-resource metadata (RFC 9728) and authorization-server metadata (RFC 8414);
//! - client ID metadata documents (draft-ietf-oauth-client-id-metadata-document), which MCP
//!   prefers and Claude uses by default, and dynamic client registration (RFC 7591);
//! - the authorization-code grant with PKCE S256 only, bound to the resource (RFC 8707);
//! - opaque access tokens, refresh tokens rotated on every use (reuse revokes the grant), and
//!   revocation (RFC 7009).
//!
//! How a person signs in is an [`IdentityProvider`]: [`Accounts`] (named accounts with Argon2id
//! password hashes, for a single user or a small team) is built in; an upstream OpenID Connect
//! login can implement the same trait with [`Begin::Redirect`] and `/oauth/callback`.
//!
//! The application keeps its own resource (`/mcp`): it calls [`OAuth::verify`] on a bearer token
//! and answers `401` with [`OAuth::challenge`] as `WWW-Authenticate`. [`OAuth::router`] serves
//! every OAuth endpoint; [`is_endpoint`] tells the application which paths are public.
//!
//! Clients and refresh tokens persist in a JSON file (mode 0600) when a store path is set; access
//! tokens, codes and pending logins live in memory (a restart makes clients refresh). Tokens are
//! kept only as SHA-256 hashes.

mod accounts;
mod cimd;
mod page;

pub use accounts::{Account, Accounts, Lockout, hash_password};

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Digest;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Codes are exchanged within seconds; a minute covers slow networks.
const CODE_TTL_S: u64 = 60;
/// A login page may sit open this long.
const LOGIN_TTL_S: u64 = 600;
/// Wrong answers on one login page before it is closed.
const LOGIN_ATTEMPTS: u32 = 5;
const MAX_CLIENTS: usize = 1000;
const MAX_LOGINS: usize = 10_000;
const MAX_REDIRECT_URIS: usize = 10;
/// A registration request's body, at most: it is stored, and anyone may send one.
const MAX_REGISTRATION_BYTES: usize = 4096;

/// What the server is and how long its tokens live.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The public origin the server is reached at, `https://host[:port]` (`http://` only for a
    /// loopback host): the issuer, and the base of every endpoint URL.
    pub issuer: String,
    /// Path of the protected MCP endpoint on the issuer, e.g. `/mcp`.
    pub resource_path: String,
    /// Every scope the application knows, in the order the login page lists them.
    pub scopes: Vec<String>,
    pub access_ttl: Duration,
    pub refresh_ttl: Duration,
    /// JSON file for clients and refresh tokens; `None` keeps them in memory only.
    pub store: Option<PathBuf>,
    /// Shown on the login page.
    pub service_name: String,
    /// Tests only: fetch client metadata documents from `http://` loopback addresses. Never
    /// set this in production: it lets a client_id point at this machine.
    #[doc(hidden)]
    pub test_loopback_client_documents: bool,
}

impl Settings {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.issuer)
    }

    /// The resource identifier: the MCP endpoint's URL.
    pub fn resource(&self) -> String {
        self.url(&self.resource_path)
    }
}

/// Who signed in and what they may do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub subject: String,
    pub scopes: Vec<String>,
    /// Changes when the person's credentials do (for [`Accounts`], a fingerprint of the password
    /// hash). A refresh that finds another stamp ends the sign-in: a new password signs everyone
    /// out.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stamp: String,
}

/// Why a sign-in did not succeed. The message is shown to the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Wrong credentials, a locked account: counts toward the sign-in's attempt limit.
    Denied(String),
    /// The provider could not check now (too busy): try again; not counted.
    Busy(String),
}

/// One input of a login form.
#[derive(Debug, Clone)]
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub secret: bool,
}

/// How a login starts.
pub enum Begin {
    /// These fields on the consent page; their values go to [`IdentityProvider::finish`].
    Form(Vec<Field>),
    /// Send the browser here (an upstream identity provider). It must come back to
    /// `<issuer>/oauth/callback` with `state` set to the login id given to `begin`; the query
    /// goes to [`IdentityProvider::finish`].
    Redirect(String),
}

/// How a person proves who they are. Swap the built-in [`Accounts`] for another login.
pub trait IdentityProvider: Send + Sync + 'static {
    fn begin(&self, login: &str) -> Begin;
    /// The person from the form fields or the callback query, or why not.
    fn finish(&self, input: &HashMap<String, String>) -> impl Future<Output = Result<Principal, Refused>> + Send;
    /// The person as of now, when a refresh token is used: `None` ends the grant (account
    /// removed); the scopes returned replace the grant's (never wider than it).
    fn refresh(&self, p: &Principal) -> Option<Principal> {
        Some(p.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Client {
    name: String,
    redirect_uris: Vec<String>,
    created_s: u64,
    last_used_s: u64,
    /// The client_id's host, for a client from a metadata document: shown on the consent page,
    /// since that host vouches for the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Grant {
    principal: Principal,
    client_id: String,
    /// All tokens issued from one authorization share it; reuse of a rotated refresh token
    /// revokes the whole family.
    family: String,
    expires_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RefreshToken {
    grant: Grant,
    /// Rotated out: presenting it again means it leaked.
    used: bool,
}

#[derive(Debug, Clone)]
struct Login {
    client_id: String,
    client_name: String,
    /// For a metadata-document client: the client_id's host, which vouches for it.
    client_host: Option<String>,
    redirect_uri: String,
    state: Option<String>,
    challenge: String,
    scopes: Vec<String>,
    expires_s: u64,
    attempts: u32,
}

#[derive(Debug, Clone)]
struct Code {
    login: Login,
    principal: Principal,
    expires_s: u64,
}

/// What persists across restarts.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    clients: HashMap<String, Client>,
    /// SHA-256 (hex) of the token → the token.
    refresh: HashMap<String, RefreshToken>,
}

#[derive(Default)]
struct Live {
    saved: Saved,
    /// Bumped by every change to `saved`; numbers the snapshots written to the store.
    version: u64,
    access: HashMap<String, Grant>,
    codes: HashMap<String, Code>,
    logins: HashMap<String, Login>,
}

/// The authorization server and resource-server check.
pub struct OAuth<P> {
    settings: Settings,
    provider: P,
    live: Mutex<Live>,
    documents: cimd::Documents,
    /// The version of the snapshot last written to the store.
    written: Mutex<u64>,
}

fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// 32 random bytes, base64url: an unguessable token, code or id.
fn random() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("the OS random source");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn sha256(s: &str) -> String {
    sha2::Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// PKCE S256: `BASE64URL(SHA256(verifier)) == challenge`; the verifier is 43–128 unreserved chars.
fn pkce_ok(verifier: &str, challenge: &str) -> bool {
    let valid = (43..=128).contains(&verifier.len()) && verifier.chars().all(|c| c.is_ascii_alphanumeric() || "-._~".contains(c));
    valid && base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes())) == challenge
}

/// A redirect URI a public client may register: `https://`, `http://` on a loopback host, or a
/// private-use scheme of a native app (`cursor://…`), never a script or local-file scheme.
fn redirect_uri_ok(uri: &str) -> bool {
    if uri.len() > 2000 || uri.contains('#') || uri.contains('\\') || uri.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    // No userinfo: `http://localhost:1@evil.example/` is a request to evil.example.
    if let Some((_, rest)) = uri.split_once("://")
        && rest.split(['/', '?']).next().unwrap_or_default().contains('@')
    {
        return false;
    }
    let Some((scheme, rest)) = uri.split_once(':') else { return false };
    let scheme = scheme.to_ascii_lowercase();
    match scheme.as_str() {
        // A host is required: the consent page shows it as the destination (security #81).
        "https" => rest.strip_prefix("//").is_some_and(|r| {
            let authority = r.split(['/', '?']).next().unwrap_or_default();
            let host = match authority.strip_prefix('[') {
                Some(v6) => v6.split(']').next().unwrap_or_default(),
                None => authority.split(':').next().unwrap_or_default(),
            };
            !host.is_empty()
        }),
        "http" => {
            let host = rest.strip_prefix("//").unwrap_or_default();
            let host = host.split(['/', '?']).next().unwrap_or_default();
            let host = match host.strip_prefix('[') {
                Some(v6) => v6.split(']').next().unwrap_or_default(),
                None => host.split(':').next().unwrap_or_default(),
            };
            matches!(host, "localhost" | "127.0.0.1" | "::1")
        }
        "javascript" | "data" | "file" | "vbscript" | "about" | "blob" | "ftp" | "ws" | "wss" => false,
        s => {
            !s.is_empty()
                && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        }
    }
}

/// Whether a requested redirect URI matches a registered one: exactly, or, for `http` on a
/// loopback host, with any port (RFC 8252 §7.3: native apps pick a free port at run time).
fn redirect_matches(registered: &str, requested: &str) -> bool {
    // The authority must be exactly host[:digits]: `http://localhost:1@evil.example/` is a
    // request to evil.example, not to a loopback port.
    fn without_port(uri: &str) -> Option<String> {
        let rest = uri.strip_prefix("http://")?;
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let (host, port) = match authority.strip_prefix('[') {
            Some(v6) => {
                let (h, after) = v6.split_once(']')?;
                (format!("[{h}]"), after.strip_prefix(':'))
            }
            None => match authority.split_once(':') {
                Some((h, p)) => (h.to_string(), Some(p)),
                None => (authority.to_string(), None),
            },
        };
        if port.is_some_and(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
            return None;
        }
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]").then(|| format!("http://{host}{tail}"))
    }
    if !redirect_uri_ok(requested) {
        return false;
    }
    registered == requested || without_port(registered).is_some_and(|r| without_port(requested).is_some_and(|q| q == r))
}

/// The host part of a redirect URI, for the consent page ("you will return to …").
fn destination(uri: &str) -> String {
    let rest = uri.split_once("://").map_or(uri, |(_, r)| r);
    rest.split(['/', '?']).next().unwrap_or(rest).to_string()
}

/// Whether `path` is served by [`OAuth::router`] (public: no bearer token needed).
pub fn is_endpoint(path: &str) -> bool {
    path.starts_with("/.well-known/oauth-") || path.starts_with("/oauth/")
}

fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error": error, "error_description": description}))).into_response()
}

impl<P: IdentityProvider> OAuth<P> {
    /// The server with its saved clients and refresh tokens loaded from `settings.store`.
    pub fn new(settings: Settings, provider: P) -> anyhow::Result<Arc<Self>> {
        anyhow::ensure!(!settings.issuer.ends_with('/'), "the issuer has no trailing slash: {}", settings.issuer);
        let saved = match &settings.store {
            Some(p) if p.exists() => {
                let text = std::fs::read_to_string(p).map_err(|e| anyhow::anyhow!("reading {}: {e}", p.display()))?;
                serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("parsing {}: {e}", p.display()))?
            }
            _ => Saved::default(),
        };
        let documents = cimd::Documents::new(settings.test_loopback_client_documents);
        Ok(Arc::new(OAuth {
            settings,
            provider,
            live: Mutex::new(Live { saved, ..Default::default() }),
            documents,
            written: Mutex::new(0),
        }))
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops whatever has expired.
    fn prune(live: &mut Live, now: u64) {
        live.access.retain(|_, g| g.expires_s > now);
        live.codes.retain(|_, c| c.expires_s > now);
        live.logins.retain(|_, l| l.expires_s > now);
        live.saved.refresh.retain(|_, r| r.grant.expires_s > now);
    }

    /// Writes clients and refresh tokens (atomically, mode 0600), after releasing the lock, so
    /// token checks never wait for the disk; an older snapshot never replaces a newer one.
    /// Errors are logged: a failed write costs a re-login after a restart, not a refusal now.
    fn save(&self, mut live: std::sync::MutexGuard<'_, Live>) {
        let Some(path) = &self.settings.store else { return };
        live.version += 1;
        let (version, bytes) = (live.version, serde_json::to_vec(&live.saved));
        drop(live);
        let mut written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        if *written >= version {
            return;
        }
        let write = || -> anyhow::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, bytes?)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
            }
            std::fs::rename(&tmp, path)?;
            Ok(())
        };
        match write() {
            Ok(()) => *written = version,
            Err(e) => tracing::error!("saving OAuth clients and refresh tokens to {}: {e:#}", path.display()),
        }
    }

    /// The person behind a bearer token, if it is a live access token of this server.
    pub fn verify(&self, token: &str) -> Option<Principal> {
        let live = self.lock();
        live.access.get(&sha256(token)).filter(|g| g.expires_s > now_s()).map(|g| g.principal.clone())
    }

    /// The `WWW-Authenticate` value for a `401` on the resource: where its metadata is.
    pub fn challenge(&self) -> String {
        format!(
            "Bearer resource_metadata=\"{}\"",
            self.settings.url(&format!("/.well-known/oauth-protected-resource{}", self.settings.resource_path))
        )
    }

    /// Every OAuth endpoint. Merge it into the application's router, outside its bearer auth.
    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/.well-known/oauth-protected-resource", get(Self::resource_metadata))
            .route("/.well-known/oauth-protected-resource/{*resource}", get(Self::resource_metadata))
            .route("/.well-known/oauth-authorization-server", get(Self::server_metadata))
            .route("/.well-known/oauth-authorization-server/{*issuer}", get(Self::server_metadata))
            .route("/oauth/register", post(Self::register))
            .route("/oauth/authorize", get(Self::authorize).post(Self::authorize_submit))
            .route("/oauth/callback", get(Self::callback))
            .route("/oauth/token", post(Self::token))
            .route("/oauth/revoke", post(Self::revoke))
            .layer(axum::middleware::from_fn(cors))
            .with_state(self.clone())
    }

    async fn resource_metadata(State(s): State<Arc<Self>>) -> Response {
        Json(json!({
            "resource": s.settings.resource(),
            "authorization_servers": [s.settings.issuer],
            "scopes_supported": s.settings.scopes,
            "bearer_methods_supported": ["header"],
            "resource_name": s.settings.service_name,
        }))
        .into_response()
    }

    async fn server_metadata(State(s): State<Arc<Self>>) -> Response {
        let u = |p: &str| s.settings.url(p);
        Json(json!({
            "issuer": s.settings.issuer,
            "authorization_endpoint": u("/oauth/authorize"),
            "token_endpoint": u("/oauth/token"),
            "registration_endpoint": u("/oauth/register"),
            "revocation_endpoint": u("/oauth/revoke"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "revocation_endpoint_auth_methods_supported": ["none"],
            "scopes_supported": s.settings.scopes,
            "authorization_response_iss_parameter_supported": true,
            "client_id_metadata_document_supported": true,
        }))
        .into_response()
    }

    /// RFC 7591, public clients only.
    async fn register(State(s): State<Arc<Self>>, body: axum::body::Bytes) -> Response {
        let bad = |d: &str| oauth_error(StatusCode::BAD_REQUEST, "invalid_client_metadata", d);
        if body.len() > MAX_REGISTRATION_BYTES {
            return bad(&format!("the registration is larger than {MAX_REGISTRATION_BYTES} bytes"));
        }
        let Ok(req) = serde_json::from_slice::<serde_json::Value>(&body) else { return bad("the body must be a JSON object") };
        let uris: Vec<String> =
            req["redirect_uris"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect()).unwrap_or_default();
        if uris.is_empty() || uris.len() > MAX_REDIRECT_URIS || req["redirect_uris"].as_array().is_some_and(|a| a.len() != uris.len()) {
            return oauth_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "1 to 10 redirect_uris (strings) are required");
        }
        if let Some(u) = uris.iter().find(|u| !redirect_uri_ok(u)) {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_redirect_uri",
                &format!("not allowed: {u} (https, http on a loopback host, or an app scheme)"),
            );
        }
        match req["token_endpoint_auth_method"].as_str() {
            None | Some("none") => {}
            Some(m) => return bad(&format!("token_endpoint_auth_method {m:?}: only \"none\" (public clients with PKCE)")),
        }
        let name: String = req["client_name"].as_str().unwrap_or("unnamed client").chars().take(100).collect();
        let now = now_s();
        let id = random();
        {
            let mut live = s.lock();
            Self::prune(&mut live, now);
            if live.saved.clients.len() >= MAX_CLIENTS {
                // Make room: a client with no live grant, preferring one idle long enough that it
                // is not in the middle of a sign-in, then the least recently used. Registration is
                // open to anyone, so a flood of them must not lock real clients out.
                let held: std::collections::HashSet<&String> = live.saved.refresh.values().map(|r| &r.grant.client_id).collect();
                let idle = live
                    .saved
                    .clients
                    .iter()
                    .filter(|(k, _)| !held.contains(k))
                    .min_by_key(|(_, c)| (c.last_used_s + LOGIN_TTL_S >= now, c.last_used_s))
                    .map(|(k, _)| k.clone());
                match idle {
                    Some(k) => {
                        live.saved.clients.remove(&k);
                    }
                    None => return oauth_error(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", "too many registered clients"),
                }
            }
            live.saved.clients.insert(
                id.clone(),
                Client { name: name.clone(), redirect_uris: uris.clone(), created_s: now, last_used_s: now, host: None },
            );
            s.save(live);
        }
        tracing::info!(client = %name, "OAuth client registered");
        (
            StatusCode::CREATED,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "client_id": id,
                "client_id_issued_at": now,
                "client_name": name,
                "redirect_uris": uris,
                "token_endpoint_auth_method": "none",
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
            })),
        )
            .into_response()
    }

    /// Sends an error to the client's redirect URI (only once that URI is known to be the
    /// client's own).
    fn redirect_error(redirect_uri: &str, error: &str, state: Option<&str>) -> Response {
        let mut q = form_urlencoded::Serializer::new(String::new());
        q.append_pair("error", error);
        if let Some(st) = state {
            q.append_pair("state", st);
        }
        let sep = if redirect_uri.contains('?') { '&' } else { '?' };
        Redirect::to(&format!("{redirect_uri}{sep}{}", q.finish())).into_response()
    }

    /// `GET /oauth/authorize`: checks the request, then shows the login and consent page.
    async fn authorize(State(s): State<Arc<Self>>, Query(q): Query<HashMap<String, String>>) -> Response {
        let get = |k: &str| q.get(k).map(String::as_str).filter(|v| !v.is_empty());
        let (Some(client_id), Some(redirect_uri)) = (get("client_id"), get("redirect_uri")) else {
            return page::error(&s.settings.service_name, "This sign-in link is incomplete (client_id and redirect_uri are required).");
        };
        let client = if cimd::is_document(client_id) {
            match s.documents.get(client_id, &s.settings.issuer).await {
                Ok(c) => c,
                Err(e) => return page::error(&s.settings.service_name, &e),
            }
        } else {
            // Touched, so a client in the middle of a sign-in is never the one evicted.
            let client = s.lock().saved.clients.get_mut(client_id).map(|c| {
                c.last_used_s = now_s();
                c.clone()
            });
            let Some(client) = client else {
                return page::error(&s.settings.service_name, "This application is not registered here. Add the connector again.");
            };
            client
        };
        if !client.redirect_uris.iter().any(|u| redirect_matches(u, redirect_uri)) {
            return page::error(&s.settings.service_name, "This sign-in link returns to an address the application did not register.");
        }
        // From here errors go back to the client.
        let state = get("state");
        if get("response_type") != Some("code") {
            return Self::redirect_error(redirect_uri, "unsupported_response_type", state);
        }
        let (Some(challenge), Some("S256")) = (get("code_challenge"), get("code_challenge_method")) else {
            return Self::redirect_error(redirect_uri, "invalid_request", state);
        };
        if let Some(r) = get("resource")
            && r.trim_end_matches('/') != s.settings.resource()
            && r.trim_end_matches('/') != s.settings.issuer
        {
            return Self::redirect_error(redirect_uri, "invalid_target", state);
        }
        let scopes: Vec<String> = match get("scope") {
            None => s.settings.scopes.clone(),
            Some(sc) => sc.split(' ').filter(|x| !x.is_empty()).map(String::from).collect(),
        };
        if scopes.is_empty() || scopes.iter().any(|x| !s.settings.scopes.contains(x)) {
            return Self::redirect_error(redirect_uri, "invalid_scope", state);
        }
        let login_id = random();
        let login = Login {
            client_id: client_id.into(),
            client_name: client.name.clone(),
            client_host: client.host.clone(),
            redirect_uri: redirect_uri.into(),
            state: state.map(String::from),
            challenge: challenge.into(),
            scopes,
            expires_s: now_s() + LOGIN_TTL_S,
            attempts: 0,
        };
        {
            let mut live = s.lock();
            Self::prune(&mut live, now_s());
            if live.logins.len() >= MAX_LOGINS {
                // A flood of abandoned sign-ins must not block new ones: drop the oldest.
                if let Some(oldest) = live.logins.iter().min_by_key(|(_, l)| l.expires_s).map(|(k, _)| k.clone()) {
                    live.logins.remove(&oldest);
                }
            }
            live.logins.insert(login_id.clone(), login.clone());
        }
        match s.provider.begin(&login_id) {
            Begin::Redirect(url) => Redirect::to(&url).into_response(),
            Begin::Form(fields) => page::login(
                &s.settings.service_name,
                (&login.client_name, login.client_host.as_deref()),
                &destination(redirect_uri),
                &login.scopes,
                &login_id,
                &fields,
                None,
            ),
        }
    }

    /// `POST /oauth/authorize`: the login form, with `login` and `action` (allow / deny).
    async fn authorize_submit(State(s): State<Arc<Self>>, Form(f): Form<HashMap<String, String>>) -> Response {
        let login_id = f.get("login").cloned().unwrap_or_default();
        if f.get("action").map(String::as_str) == Some("deny") {
            let login = s.lock().logins.remove(&login_id);
            return match login {
                Some(l) => Self::redirect_error(&l.redirect_uri, "access_denied", l.state.as_deref()),
                None => page::error(&s.settings.service_name, "This sign-in has expired. Start again from the application."),
            };
        }
        s.finish(&login_id, &f).await
    }

    /// `GET /oauth/callback`: an upstream identity provider returning (`state` = login id).
    async fn callback(State(s): State<Arc<Self>>, Query(q): Query<HashMap<String, String>>) -> Response {
        let login_id = q.get("state").cloned().unwrap_or_default();
        // Only a provider that redirects comes back here; a form login (a password) never takes
        // its input from a URL, where proxies log it.
        if matches!(s.provider.begin(&login_id), Begin::Form(_)) {
            return page::error(&s.settings.service_name, "This sign-in does not use a callback.");
        }
        s.finish(&login_id, &q).await
    }

    /// Signs the person in through the provider and sends the client a code.
    async fn finish(&self, login_id: &str, input: &HashMap<String, String>) -> Response {
        // The attempt counts before the (slow) check, so parallel posts cannot exceed the limit.
        let login = {
            let mut live = self.lock();
            match live.logins.get_mut(login_id) {
                Some(l) if l.attempts >= LOGIN_ATTEMPTS => {
                    live.logins.remove(login_id);
                    return page::error(&self.settings.service_name, "Too many failed attempts. Start again from the application.");
                }
                Some(l) => {
                    l.attempts += 1;
                    l.clone()
                }
                None => return page::error(&self.settings.service_name, "This sign-in has expired. Start again from the application."),
            }
        };
        let principal = match self.provider.finish(input).await {
            Ok(p) => p,
            Err(refused) => {
                let mut live = self.lock();
                let Some(l) = live.logins.get_mut(login_id) else {
                    return page::error(&self.settings.service_name, "This sign-in has expired. Start again from the application.");
                };
                let message = match refused {
                    Refused::Denied(m) => m,
                    Refused::Busy(m) => {
                        l.attempts = l.attempts.saturating_sub(1); // not the person's fault
                        m
                    }
                };
                drop(live);
                return match self.provider.begin(login_id) {
                    Begin::Form(fields) => page::login(
                        &self.settings.service_name,
                        (&login.client_name, login.client_host.as_deref()),
                        &destination(&login.redirect_uri),
                        &login.scopes,
                        login_id,
                        &fields,
                        Some(&message),
                    ),
                    Begin::Redirect(_) => page::error(&self.settings.service_name, &message),
                };
            }
        };
        let granted: Vec<String> = login.scopes.iter().filter(|x| principal.scopes.contains(x)).cloned().collect();
        let mut live = self.lock();
        let Some(login) = live.logins.remove(login_id) else {
            return page::error(&self.settings.service_name, "This sign-in has expired. Start again from the application.");
        };
        if granted.is_empty() {
            drop(live);
            return Self::redirect_error(&login.redirect_uri, "access_denied", login.state.as_deref());
        }
        let code = random();
        let principal = Principal { subject: principal.subject, scopes: granted, stamp: principal.stamp };
        tracing::info!(subject = %principal.subject, scopes = ?principal.scopes, "OAuth sign-in");
        live.codes.insert(sha256(&code), Code { login: login.clone(), principal, expires_s: now_s() + CODE_TTL_S });
        drop(live);
        let mut q = form_urlencoded::Serializer::new(String::new());
        q.append_pair("code", &code);
        if let Some(st) = &login.state {
            q.append_pair("state", st);
        }
        q.append_pair("iss", &self.settings.issuer);
        let sep = if login.redirect_uri.contains('?') { '&' } else { '?' };
        Redirect::to(&format!("{}{sep}{}", login.redirect_uri, q.finish())).into_response()
    }

    /// Issues an access and a refresh token for `grant` (a new family member).
    /// The sign-in (grant family) ends at `grant_end_s`: it lasts `refresh_ttl` from the sign-in,
    /// and refreshing does not extend it.
    fn issue(
        &self,
        mut live: std::sync::MutexGuard<'_, Live>,
        principal: Principal,
        client_id: &str,
        family: &str,
        grant_end_s: u64,
    ) -> Response {
        let now = now_s();
        let (access, refresh) = (random(), random());
        let grant = |expires_s: u64| Grant { principal: principal.clone(), client_id: client_id.into(), family: family.into(), expires_s };
        let access_end = (now + self.settings.access_ttl.as_secs()).min(grant_end_s);
        live.access.insert(sha256(&access), grant(access_end));
        live.saved.refresh.insert(sha256(&refresh), RefreshToken { grant: grant(grant_end_s), used: false });
        if let Some(c) = live.saved.clients.get_mut(client_id) {
            c.last_used_s = now;
        }
        self.save(live);
        (
            [(header::CACHE_CONTROL, "no-store"), (header::PRAGMA, "no-cache")],
            Json(json!({
                "access_token": access,
                "token_type": "Bearer",
                "expires_in": access_end.saturating_sub(now),
                "refresh_token": refresh,
                "scope": principal.scopes.join(" "),
            })),
        )
            .into_response()
    }

    /// Ends every token of a grant family.
    fn revoke_family(live: &mut Live, family: &str) {
        live.access.retain(|_, g| g.family != family);
        live.saved.refresh.retain(|_, r| r.grant.family != family);
    }

    /// `POST /oauth/token`: authorization_code (with PKCE) and refresh_token (rotating).
    async fn token(State(s): State<Arc<Self>>, Form(f): Form<HashMap<String, String>>) -> Response {
        let get = |k: &str| f.get(k).map(String::as_str).unwrap_or_default();
        let grant_err = |d: &str| oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", d);
        let client_id = get("client_id");
        let mut live = s.lock();
        Self::prune(&mut live, now_s());
        match get("grant_type") {
            "authorization_code" => {
                // A code is single-use: removed before it is checked.
                let Some(code) = live.codes.remove(&sha256(get("code"))) else { return grant_err("unknown or expired code") };
                if code.login.client_id != client_id {
                    return grant_err("the code was issued to another client");
                }
                if code.login.redirect_uri != get("redirect_uri") {
                    return grant_err("redirect_uri differs from the authorization request");
                }
                if !pkce_ok(get("code_verifier"), &code.login.challenge) {
                    return grant_err("code_verifier does not match the code_challenge");
                }
                if let Some(r) = f.get("resource")
                    && r.trim_end_matches('/') != s.settings.resource()
                    && r.trim_end_matches('/') != s.settings.issuer
                {
                    return oauth_error(StatusCode::BAD_REQUEST, "invalid_target", "unknown resource");
                }
                let (family, end) = (random(), now_s() + s.settings.refresh_ttl.as_secs());
                s.issue(live, code.principal, client_id, &family, end)
            }
            "refresh_token" => {
                let key = sha256(get("refresh_token"));
                let Some(old) = live.saved.refresh.get(&key).cloned() else { return grant_err("unknown or expired refresh token") };
                if old.grant.client_id != client_id {
                    return grant_err("the refresh token was issued to another client");
                }
                if old.used {
                    // A rotated-out token came back: it leaked. End the whole grant.
                    tracing::warn!(subject = %old.grant.principal.subject, "a used refresh token was presented again; revoking the grant");
                    Self::revoke_family(&mut live, &old.grant.family);
                    s.save(live);
                    return grant_err("refresh token already used; sign in again");
                }
                let Some(now) = s.provider.refresh(&old.grant.principal) else {
                    Self::revoke_family(&mut live, &old.grant.family);
                    s.save(live);
                    return grant_err("the account no longer exists");
                };
                if now.stamp != old.grant.principal.stamp {
                    Self::revoke_family(&mut live, &old.grant.family);
                    s.save(live);
                    return grant_err("the account's password changed; sign in again");
                }
                let scopes: Vec<String> = old.grant.principal.scopes.iter().filter(|x| now.scopes.contains(x)).cloned().collect();
                if scopes.is_empty() {
                    Self::revoke_family(&mut live, &old.grant.family);
                    s.save(live);
                    return grant_err("the account no longer has any of the granted scopes");
                }
                if let Some(r) = live.saved.refresh.get_mut(&key) {
                    r.used = true;
                }
                // The new tokens end when the sign-in does.
                s.issue(
                    live,
                    Principal { subject: now.subject, scopes, stamp: now.stamp },
                    client_id,
                    &old.grant.family,
                    old.grant.expires_s,
                )
            }
            "" => oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "grant_type is required"),
            g => oauth_error(StatusCode::BAD_REQUEST, "unsupported_grant_type", &format!("{g:?}")),
        }
    }

    /// `POST /oauth/revoke` (RFC 7009): always `200`; a refresh token ends its whole grant.
    async fn revoke(State(s): State<Arc<Self>>, Form(f): Form<HashMap<String, String>>) -> Response {
        let key = sha256(f.get("token").map(String::as_str).unwrap_or_default());
        let mut live = s.lock();
        let family =
            live.saved.refresh.get(&key).map(|r| r.grant.family.clone()).or_else(|| live.access.get(&key).map(|g| g.family.clone()));
        if let Some(fam) = family {
            if live.saved.refresh.contains_key(&key) {
                Self::revoke_family(&mut live, &fam);
            } else {
                live.access.remove(&key);
            }
            s.save(live);
        }
        StatusCode::OK.into_response()
    }
}

/// Browser-based clients (the MCP Inspector) call discovery, registration and the token
/// endpoint from another origin. They carry no cookies, so any origin may read them.
async fn cors(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let preflight = req.method() == Method::OPTIONS;
    let mut resp = if preflight { StatusCode::NO_CONTENT.into_response() } else { next.run(req).await };
    let h: &mut HeaderMap = resp.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    if preflight {
        h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS"));
        h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("Content-Type, Authorization, MCP-Protocol-Version"));
        h.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
    }
    resp
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256() {
        // RFC 7636 appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert!(pkce_ok(verifier, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(!pkce_ok(verifier, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cX"));
        assert!(!pkce_ok("short", "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
    }

    #[test]
    fn redirect_uris_a_public_client_may_register() {
        for ok in [
            "https://claude.ai/api/mcp/auth_callback",
            "https://chatgpt.com/connector_platform_oauth_redirect",
            "http://localhost:33418/callback",
            "http://127.0.0.1/cb",
            "http://[::1]:8080/cb",
            "cursor://anysphere.cursor-retrieval/oauth/callback",
        ] {
            assert!(redirect_uri_ok(ok), "{ok}");
        }
        for bad in [
            "https:///cb", // no host: the consent page would show an empty destination (security #81)
            "https://:443/cb",
            "http://evil.example/cb",
            "http://localhost.evil.example/cb",
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
            "https://x.example/cb#frag",
            "http://localhost:1@evil.example/cb",
            "https://claude.ai@evil.example/cb",
            "http://localhost\\@evil.example/cb",
            "https://x.example/ cb",
            "noscheme",
            "https:",
        ] {
            assert!(!redirect_uri_ok(bad), "{bad}");
        }
    }

    #[test]
    fn loopback_redirects_may_use_any_port() {
        assert!(redirect_matches("http://127.0.0.1/cb", "http://127.0.0.1:53121/cb"));
        assert!(redirect_matches("http://localhost:1/cb?x=1", "http://localhost:2/cb?x=1"));
        assert!(redirect_matches("http://[::1]/cb", "http://[::1]:8080/cb"));
        assert!(!redirect_matches("http://127.0.0.1/cb", "http://127.0.0.1:1/other"), "the path must match");
        assert!(!redirect_matches("https://claude.ai/cb", "https://claude.ai:444/cb"), "only loopback http");
        assert!(!redirect_matches("http://localhost/cb", "http://localhost.evil/cb"));
        for evil in [
            "http://localhost:1@evil.example/cb",
            "http://127.0.0.1:1@evil.example/cb",
            "http://localhost:x/cb",
            "http://localhost:/cb",
            "http://localhost:1\\@evil.example/cb",
            "http://localhost:1/cb#x",
            "http://localhost:1\r\nX: y/cb",
        ] {
            assert!(!redirect_matches("http://localhost/cb", evil), "{evil}");
        }
    }

    #[test]
    fn endpoints_are_public_and_nothing_else() {
        assert!(is_endpoint("/oauth/token") && is_endpoint("/.well-known/oauth-protected-resource/mcp"));
        assert!(!is_endpoint("/mcp") && !is_endpoint("/api/v1/query") && !is_endpoint("/.well-known/other"));
    }
}
