//! tiny-eye HTTP server. Routes, auth scopes, response types and MCP tools are generated from
//! `api/openapi.yaml` (see build.rs); this crate holds the handlers and the protocol decoders.

pub mod grpc;
pub mod handlers;
pub mod mcp;
pub mod receivers;
pub mod schemas;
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
    /// token → scopes; empty = auth disabled.
    pub tokens: Arc<HashMap<String, Vec<Scope>>>,
}

impl AppState {
    pub fn new(node: Arc<Node>, dashboards: Vec<Dashboard>) -> anyhow::Result<AppState> {
        let tokens = load_tokens(&node.cfg)?;
        node.set_materialized(engine::dashboards::materialized(&dashboards));
        Ok(AppState { node, dashboards: Arc::new(std::sync::RwLock::new(dashboards)), tokens: Arc::new(tokens) })
    }
}

fn load_tokens(cfg: &Config) -> anyhow::Result<HashMap<String, Vec<Scope>>> {
    let mut out = HashMap::new();
    for t in &cfg.auth.tokens {
        let token = std::env::var(&t.token_env).map_err(|_| anyhow::anyhow!("auth token env {} is not set", t.token_env))?;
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
        // The web UI's static files are public (they hold no data); any other unknown route,
        // including every unknown /api path, fails closed.
        .unwrap_or(if method == "GET" && web::is_ui_path(path) { Scope::Public } else { Scope::Admin })
}

impl AppState {
    /// The scopes an `Authorization` header grants: `None` when auth is off (everything is
    /// allowed), `Some(empty)` for a missing or unknown token.
    pub fn scopes(&self, authorization: Option<&str>) -> Option<Vec<Scope>> {
        if self.tokens.is_empty() {
            return None;
        }
        let token = authorization.and_then(|h| h.strip_prefix("Bearer "));
        Some(token.and_then(|t| self.tokens.get(t)).cloned().unwrap_or_default())
    }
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
        let body = axum::body::to_bytes(resp.into_body(), 64 << 20).await?;
        Ok((status, String::from_utf8_lossy(&body).into_owned()))
    }
}

/// Bearer-token auth (SPEC §11): each operation's `x-scope` must be granted; `admin` grants all.
pub async fn auth(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let header = req.headers().get(axum::http::header::AUTHORIZATION).and_then(|h| h.to_str().ok());
    let Some(scopes) = st.scopes(header) else { return next.run(req).await };
    let need = required_scope(req.method().as_str(), req.uri().path());
    if need == Scope::Public {
        return next.run(req).await;
    }
    let known = header.and_then(|h| h.strip_prefix("Bearer ")).is_some_and(|t| st.tokens.contains_key(t));
    match known.then_some(&scopes) {
        None => (StatusCode::UNAUTHORIZED, "missing or unknown bearer token\n").into_response(),
        Some(s) if s.contains(&need) || s.contains(&Scope::Admin) => next.run(req).await,
        // A known token without the scope: asking again with the same token will not help.
        Some(_) => (StatusCode::FORBIDDEN, format!("this token lacks the {need:?} scope\n").to_lowercase()).into_response(),
    }
}

/// Largest request body (HTTP) or message (gRPC) a client may send.
pub const BODY_LIMIT: usize = 64 << 20;

/// The full HTTP app: generated routes + auth + body limit.
pub fn app(state: AppState) -> axum::Router {
    api::router(state.clone())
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

    #[test]
    fn every_mcp_tool_schema_is_json() {
        assert!(!api::MCP_TOOLS.is_empty());
        for t in api::MCP_TOOLS {
            let v: serde_json::Value = serde_json::from_str(t.input_schema).expect("tool schema is JSON");
            assert_eq!(v["type"], "object", "{}", t.name);
        }
    }
}
