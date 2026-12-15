//! tiny-eye HTTP server. Routes, auth scopes, response types and MCP tools are generated from
//! `api/openapi.yaml` (see build.rs); this crate holds the handlers and the protocol decoders.

pub mod folder;
pub mod grpc;
pub mod handlers;
pub mod mcp;
pub mod receivers;
pub mod schemas;
pub mod update;
pub mod web;

#[allow(clippy::all)]
pub mod api {
    include!(concat!(env!("OUT_DIR"), "/api.rs"));
}

use api::Scope;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use engine::Node;
use engine::config::Config;
use engine::dashboards::Dashboard;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub node: Arc<Node>,
    /// Loaded from the dashboards directory at start; replaced in place by `save_dashboard`.
    pub dashboards: Arc<std::sync::RwLock<Vec<Dashboard>>>,
    /// token → scopes (`auth.tokens`).
    pub tokens: Arc<HashMap<String, Vec<Scope>>>,
    /// OAuth 2.1 sign-in for remote MCP clients (`auth.oauth.accounts`); `None` = off.
    pub oauth: Option<Arc<mcp_oauth::OAuth<mcp_oauth::Accounts>>>,
    /// The config folder's git repository: saves are committed to it; `None` = no history.
    pub repo: Option<Arc<folder::Repo>>,
}

/// Who is calling, from the `Authorization` header.
#[derive(Debug, PartialEq)]
pub enum Caller {
    /// No tokens and no OAuth accounts are configured: everything is allowed.
    AuthOff,
    /// No token, or one this node does not know.
    Unknown,
    /// A static token (`auth.tokens`) with its scopes.
    Token(Vec<Scope>),
    /// An OAuth access token (an MCP sign-in) with its scopes.
    OAuth(Vec<Scope>),
}

impl Caller {
    /// Whether the caller may use an operation needing `need`. `admin` grants every scope, but
    /// an OAuth sign-in is for MCP and never ingests.
    pub fn allows(&self, need: Scope) -> bool {
        match self {
            Caller::AuthOff => true,
            Caller::Unknown => need == Scope::Public,
            Caller::Token(s) => need == Scope::Public || s.contains(&need) || s.contains(&Scope::Admin),
            Caller::OAuth(s) => need == Scope::Public || (need != Scope::Ingest && (s.contains(&need) || s.contains(&Scope::Admin))),
        }
    }
}

/// The scopes OAuth can grant for MCP (`ingest` is not an MCP use).
const OAUTH_SCOPES: [(&str, Scope); 2] = [("query", Scope::Query), ("admin", Scope::Admin)];

impl AppState {
    pub fn new(node: Arc<Node>, dashboards: Vec<Dashboard>) -> anyhow::Result<AppState> {
        let tokens = load_tokens(&node.cfg)?;
        let oauth = oauth(&node.cfg)?;
        node.set_materialized(engine::dashboards::materialized(&dashboards));
        Ok(AppState { node, dashboards: Arc::new(std::sync::RwLock::new(dashboards)), tokens: Arc::new(tokens), oauth, repo: None })
    }

    pub fn caller(&self, authorization: Option<&str>) -> Caller {
        if self.tokens.is_empty() && self.oauth.is_none() {
            return Caller::AuthOff;
        }
        let Some(token) = authorization.and_then(|h| h.strip_prefix("Bearer ")) else { return Caller::Unknown };
        if let Some(s) = self.tokens.get(token) {
            return Caller::Token(s.clone());
        }
        match self.oauth.as_ref().and_then(|o| o.verify(token)) {
            Some(p) => Caller::OAuth(OAUTH_SCOPES.iter().filter(|(n, _)| p.scopes.iter().any(|s| s == n)).map(|(_, s)| *s).collect()),
            None => Caller::Unknown,
        }
    }

    /// The scopes an `Authorization` header grants: `None` when auth is off (everything is
    /// allowed), `Some(empty)` for a missing or unknown token.
    pub fn scopes(&self, authorization: Option<&str>) -> Option<Vec<Scope>> {
        match self.caller(authorization) {
            Caller::AuthOff => None,
            Caller::Unknown => Some(vec![]),
            Caller::Token(s) | Caller::OAuth(s) => Some(s),
        }
    }
}

fn oauth(cfg: &Config) -> anyhow::Result<Option<Arc<mcp_oauth::OAuth<mcp_oauth::Accounts>>>> {
    let o = &cfg.auth.oauth;
    if o.accounts.is_empty() {
        return Ok(None);
    }
    let name = |s: &engine::config::Scope| match s {
        engine::config::Scope::Ingest => "ingest",
        engine::config::Scope::Query => "query",
        engine::config::Scope::Admin => "admin",
    };
    let accounts = mcp_oauth::Accounts::new(
        o.accounts
            .iter()
            .map(|a| mcp_oauth::Account {
                name: a.name.clone(),
                password_hash: a.password_hash.clone(),
                scopes: a.scopes.iter().map(|s| name(s).to_string()).collect(),
            })
            .collect(),
    )?
    .with_lockout(mcp_oauth::Lockout { failures: o.lockout_failures, duration: o.lockout.0 });
    // The protected resource is the MCP endpoint, wherever openapi.yaml puts it.
    let mcp = api::OPERATIONS.iter().find(|op| op.id == "mcp_http").map(|op| op.path).unwrap_or("/mcp");
    let settings = mcp_oauth::Settings {
        issuer: cfg.server.public_url.clone(),
        resource_path: mcp.into(),
        scopes: OAUTH_SCOPES.iter().map(|(n, _)| n.to_string()).collect(),
        access_ttl: o.access_token_ttl.0,
        refresh_ttl: o.refresh_token_ttl.0,
        store: (!o.store.is_empty()).then(|| o.store.clone().into()),
        service_name: format!("tiny-eye ({})", cfg.node.id),
        test_loopback_client_documents: false,
    };
    Ok(Some(mcp_oauth::OAuth::new(settings, accounts)?))
}

/// Shortest accepted bearer token.
const MIN_TOKEN_LEN: usize = 16;

fn load_tokens(cfg: &Config) -> anyhow::Result<HashMap<String, Vec<Scope>>> {
    load_tokens_from(cfg, |name| std::env::var(name))
}

fn load_tokens_from(cfg: &Config, env: impl Fn(&str) -> Result<String, std::env::VarError>) -> anyhow::Result<HashMap<String, Vec<Scope>>> {
    let mut out = HashMap::new();
    for t in &cfg.auth.tokens {
        let token = env(&t.token_env).map_err(|_| anyhow::anyhow!("auth token env {} is not set", t.token_env))?;
        // An empty value (`VAR=`, or an undefined `${VAR}` in a compose file) would make
        // `Bearer ` with nothing after it a valid token (security #73).
        if token.trim().len() < MIN_TOKEN_LEN {
            anyhow::bail!("auth token env {} holds fewer than {MIN_TOKEN_LEN} characters", t.token_env);
        }
        let scopes = t
            .scopes
            .iter()
            .map(|s| match s {
                engine::config::Scope::Ingest => Scope::Ingest,
                engine::config::Scope::Query => Scope::Query,
                engine::config::Scope::Admin => Scope::Admin,
            })
            .collect();
        out.insert(token, scopes);
    }
    Ok(out)
}

/// The scope an incoming request needs, looked up in the generated operation table. HEAD is
/// served by GET handlers, so it needs GET's scope; anything not in the spec fails closed.
fn required_scope(method: &str, path: &str) -> Scope {
    let method = if method == "HEAD" { "GET" } else { method };
    let segs: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    api::OPERATIONS
        .iter()
        .find(|op| {
            let pat: Vec<&str> = op.path.split('/').collect();
            op.method == method && pat.len() == segs.len() && pat.iter().zip(&segs).all(|(p, s)| p.starts_with('{') || p == s)
        })
        .map(|op| op.scope)
        .or_else(|| mcp_oauth::is_endpoint(path).then_some(Scope::Public))
        // Discovery documents are public; the ones this node does not serve are a plain 404.
        .or_else(|| path.starts_with("/.well-known/").then_some(Scope::Public))
        // The web UI's static files are public (they hold no data); any other unknown route,
        // including every unknown /api path, fails closed.
        .unwrap_or(if method == "GET" && web::is_ui_path(path) { Scope::Public } else { Scope::Admin })
}

/// Whether a browser `Origin` may call the node: loopback pages (local tools such as the MCP
/// Inspector) and the node's own `server.public_url`. Other origins are refused, so a page on
/// another site cannot reach the node through a DNS name rebound to it.
pub fn origin_allowed(origin: &str, public_url: &str) -> bool {
    let origin = origin.trim_end_matches('/');
    if !public_url.is_empty() && origin.eq_ignore_ascii_case(public_url.trim_end_matches('/')) {
        return true;
    }
    let Some(rest) = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")) else { return false };
    let host = match rest.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => rest.split(':').next().unwrap_or_default(),
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// Runs MCP tool calls through this node's own router (the `/mcp` transport), with the
/// caller's `Authorization`, so each call passes the same auth and validation as over HTTP.
pub struct Local {
    pub app: axum::Router,
    pub auth: Option<String>,
}

impl mcp::Backend for Local {
    async fn send(&self, call: mcp::Call) -> anyhow::Result<(u16, String)> {
        use tower::ServiceExt;
        let mut req = axum::http::Request::builder().method(call.method).uri(&call.path);
        if let Some(a) = &self.auth {
            req = req.header(axum::http::header::AUTHORIZATION, a);
        }
        if call.body.is_some() {
            req = req.header(axum::http::header::CONTENT_TYPE, "application/json");
        }
        let req = req.body(axum::body::Body::from(call.body.unwrap_or_default()))?;
        let resp = self.app.clone().oneshot(req).await?;
        let status = resp.status().as_u16();
        let body = axum::body::to_bytes(resp.into_body(), BODY_LIMIT).await?;
        Ok((status, String::from_utf8_lossy(&body).into_owned()))
    }
}

/// The host part of a `Host` header or an origin's authority, lowercase, without the port.
fn host_name(authority: &str) -> String {
    let h = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => {
            authority.rsplit_once(':').map_or(authority, |(h, port)| if port.bytes().all(|b| b.is_ascii_digit()) { h } else { authority })
        }
    };
    h.to_ascii_lowercase()
}

/// Why a browser request must be refused before auth (security #69), if it must:
/// - an `Origin` that is not loopback, `server.public_url`, or the page the node serves itself
///   (same host and port as `Host`): a cross-site form or no-cors POST;
/// - with auth off, a `Host` that is a DNS name other than `localhost` and the host of
///   `server.public_url`: a page whose own name was rebound to this node. An IP address cannot
///   be rebound, and with auth on a page has no token to send.
fn browser_refusal(headers: &axum::http::HeaderMap, public_url: &str, auth_off: bool) -> Option<&'static str> {
    let get = |n: axum::http::header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok());
    let host = get(axum::http::header::HOST);
    if let Some(origin) = get(axum::http::header::ORIGIN) {
        let own = host.is_some_and(|h| {
            let o = origin.trim_end_matches('/');
            o.strip_prefix("http://").or_else(|| o.strip_prefix("https://")).is_some_and(|a| a.eq_ignore_ascii_case(h))
        });
        if !own && !origin_allowed(origin, public_url) {
            return Some("Origin not allowed\n");
        }
    }
    if auth_off && let Some(h) = host {
        let name = host_name(h);
        let public = public_url.split_once("://").map(|(_, rest)| host_name(rest.split('/').next().unwrap_or_default()));
        if name != "localhost" && name.parse::<std::net::IpAddr>().is_err() && public.as_deref() != Some(name.as_str()) {
            return Some("auth is off, so only localhost, an IP address or server.public_url may be used as the Host\n");
        }
    }
    None
}

/// Bearer-token auth (SPEC §11): each operation's `x-scope` must be granted; `admin` grants all.
pub async fn auth(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let need = required_scope(req.method().as_str(), req.uri().path());
    // Public routes hold no data and some must answer any origin (OAuth discovery and token
    // endpoints send CORS headers for browser-based MCP clients), so only the others are checked.
    let auth_off = st.tokens.is_empty() && st.oauth.is_none();
    if need != Scope::Public
        && let Some(why) = browser_refusal(req.headers(), &st.node.cfg.server.public_url, auth_off)
    {
        return (StatusCode::FORBIDDEN, why).into_response();
    }
    let header = req.headers().get(axum::http::header::AUTHORIZATION).and_then(|h| h.to_str().ok());
    let caller = st.caller(header);
    match &caller {
        _ if caller.allows(need) => next.run(req).await,
        // With OAuth on, the challenge says where a client finds how to get a token (MCP spec).
        Caller::Unknown => {
            let mut r = (StatusCode::UNAUTHORIZED, "missing or unknown bearer token\n").into_response();
            if let Some(v) = st.oauth.as_ref().and_then(|o| axum::http::HeaderValue::from_str(&o.challenge()).ok()) {
                r.headers_mut().insert(axum::http::header::WWW_AUTHENTICATE, v);
            }
            r
        }
        // A known token without the scope: asking again with the same token will not help.
        _ => (StatusCode::FORBIDDEN, format!("this token lacks the {need:?} scope\n").to_lowercase()).into_response(),
    }
}

/// Largest request body (HTTP) or message (gRPC) a client may send.
pub const BODY_LIMIT: usize = 64 << 20;

/// The full HTTP app: generated routes + auth + body limit.
pub fn app(state: AppState) -> axum::Router {
    let routes = match &state.oauth {
        Some(o) => api::router(state.clone()).merge(o.router()),
        None => api::router(state.clone()),
    };
    routes
        .fallback(web::serve)
        .layer(axum::middleware::from_fn_with_state(state, auth))
        .layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_come_from_the_spec() {
        assert_eq!(required_scope("POST", "/api/v1/write"), Scope::Ingest);
        assert_eq!(required_scope("POST", "/api/v1/query"), Scope::Query);
        assert_eq!(required_scope("GET", "/api/v1/dashboards/abc"), Scope::Query);
        assert_eq!(required_scope("PUT", "/api/v1/dashboards/abc"), Scope::Admin, "saving a dashboard writes a file");
        assert_eq!(required_scope("GET", "/healthz"), Scope::Public);
        assert_eq!(required_scope("HEAD", "/api/v1/catalog"), Scope::Query, "HEAD needs GET's scope");
        assert_eq!(required_scope("PUT", "/api/v1/query"), Scope::Admin, "unknown method fails closed");
        assert_eq!(required_scope("GET", "/api/v1/nope"), Scope::Admin, "unknown API path fails closed");
        assert_eq!(required_scope("GET", "/"), Scope::Public, "the UI shell is public");
        assert_eq!(required_scope("GET", "/assets/index-abc.js"), Scope::Public);
        assert_eq!(required_scope("POST", "/"), Scope::Admin);
    }

    /// Security #73: a token variable that is set but empty made `Bearer ` (nothing after) a token.
    #[test]
    fn empty_or_short_tokens_refuse_to_start() {
        let mut cfg = Config::from_layers(None, &[]).expect("defaults");
        cfg.auth.tokens = vec![engine::config::TokenSpec { token_env: "T".into(), scopes: vec![engine::config::Scope::Admin] }];
        for bad in ["", "   ", "short"] {
            assert!(load_tokens_from(&cfg, |_| Ok(bad.into())).is_err(), "{bad:?} must not become a token");
        }
        let good = load_tokens_from(&cfg, |_| Ok("0123456789abcdef".into())).expect("16 characters");
        assert!(good.contains_key("0123456789abcdef"));
    }

    #[test]
    fn every_mcp_tool_schema_is_json() {
        assert!(!api::MCP_TOOLS.is_empty());
        for t in api::MCP_TOOLS {
            let v: serde_json::Value = serde_json::from_str(t.input_schema).expect("tool schema is JSON");
            assert_eq!(v["type"], "object", "{}", t.name);
        }
    }
}
