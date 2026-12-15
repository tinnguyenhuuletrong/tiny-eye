//! One function per `operationId` in api/openapi.yaml. The generated router calls these; a
//! missing one is a compile error.

use crate::AppState;
use crate::api::types::*;
use crate::receivers;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use engine::dashboards::SaveError;
use engine::query::QueryError;
use engine::{IngestError, Rows};

pub async fn healthz() -> &'static str {
    "ok\n"
}

pub async fn self_metrics(State(st): State<AppState>) -> Response {
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], st.node.metrics.render(st.node.hot_bytes())).into_response()
}

pub async fn openapi_spec() -> Response {
    ([(header::CONTENT_TYPE, "application/yaml")], crate::api::OPENAPI_YAML).into_response()
}

fn problems(ps: Vec<tqs::Problem>) -> ProblemResponse {
    ProblemResponse {
        valid: ps.is_empty(),
        problems: ps.into_iter().map(|p| Problem { code: p.code.into(), path: p.path, message: p.message }).collect(),
    }
}

/// Problems of a query body. A body that is not JSON at all (`curl -d key=value`, a file name
/// without `@`, YAML) gets a pointer to what a body should be.
fn query_problems(body: &str, ps: Vec<tqs::Problem>) -> ProblemResponse {
    let mut r = problems(ps);
    if serde_json::from_str::<serde::de::IgnoredAny>(body).is_err() {
        for p in r.problems.iter_mut().filter(|p| p.code == "schema" && p.path == "$") {
            p.message.push_str("; the body must be a TQS JSON document (see docs/examples/query-cookbook.md)");
        }
    }
    r
}

pub async fn run_query(State(st): State<AppState>, body: String) -> Response {
    match st.node.query(&body).await {
        Ok(o) => Json(QueryResponse {
            tqs: "3".into(),
            id: o.id,
            snapshot_id: o.snapshot_id,
            freshness_s: o.freshness_s,
            partial_regions: vec![],
            series: o.series.into_iter().map(|s| Series { output: s.output, key: s.key, labels: s.labels, points: s.points }).collect(),
            rows: o.rows,
            rows_total: o.rows_total,
            truncated: o.truncated,
            elapsed_ms: o.elapsed_ms,
            materialized: o.materialized.map(|m| MaterializedInfo {
                panel: m.panel,
                resolution_ms: m.resolution_ms,
                stored_points: m.stored_points as i64,
                computed_steps: m.computed_steps,
            }),
        })
        .into_response(),
        Err(QueryError::Invalid(ps)) => (StatusCode::BAD_REQUEST, Json(query_problems(&body, ps))).into_response(),
        Err(QueryError::Failed(e)) => (StatusCode::INTERNAL_SERVER_ERROR, format!("query failed: {e:#}\n")).into_response(),
    }
}

pub async fn validate_query(body: String) -> Json<ProblemResponse> {
    Json(query_problems(&body, engine::Node::parse_and_validate(&body, engine::node::now_ms()).err().unwrap_or_default()))
}

pub async fn discover_catalog(State(st): State<AppState>) -> Response {
    match st.node.catalog().await {
        Ok(c) => Json(CatalogResponse {
            metrics: c
                .metrics
                .into_iter()
                .map(|m| CatalogMetric {
                    name: m.name,
                    r#type: m.r#type,
                    series: m.series,
                    label_keys: m.label_keys,
                    label_values: m.label_values,
                })
                .collect(),
            services: c
                .services
                .into_iter()
                .map(|s| CatalogService { name: s.name, span_names: s.span_names, log_lines: s.log_lines })
                .collect(),
            truncated: c.truncated,
        })
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    }
}

fn to_api(d: &engine::dashboards::Dashboard) -> Dashboard {
    Dashboard {
        id: d.id.clone(),
        title: d.title.clone(),
        vars: Some(d.vars.clone()),
        panels: d
            .panels
            .iter()
            .map(|p| Panel {
                query: p.query.clone(),
                materialize: p.materialize.then_some(true),
                ui: p.ui.as_ref().map(|u| PanelUi {
                    display: u.display.clone(),
                    unit: u.unit.clone(),
                    w: u.w.map(i64::from),
                    h: u.h.map(i64::from),
                }),
            })
            .collect(),
    }
}

pub async fn list_dashboards(State(st): State<AppState>) -> Json<Vec<DashboardSummary>> {
    let ds = st.dashboards.read().map(|d| d.clone()).unwrap_or_default();
    Json(ds.iter().map(|d| DashboardSummary { id: d.id.clone(), title: d.title.clone(), panels: d.panels.len() as i64 }).collect())
}

pub async fn get_dashboard(State(st): State<AppState>, Path(id): Path<String>) -> Response {
    let found = st.dashboards.read().ok().and_then(|ds| ds.iter().find(|d| d.id == id).cloned());
    match found {
        Some(d) => Json(to_api(&d)).into_response(),
        None => (StatusCode::NOT_FOUND, "unknown dashboard\n").into_response(),
    }
}

fn bad(ps: Vec<tqs::Problem>) -> Response {
    (StatusCode::BAD_REQUEST, Json(problems(ps))).into_response()
}

fn problem(code: &'static str, path: &str, message: String) -> Response {
    bad(vec![tqs::Problem { code, path: path.into(), message }])
}

/// The UI's new state of a dashboard → validated → `<dashboards dir>/<id>.yaml` → served.
pub async fn save_dashboard(State(st): State<AppState>, Path(id): Path<String>, body: String) -> Response {
    let d: engine::dashboards::Dashboard = match serde_json::from_str(&body) {
        Ok(d) => d,
        Err(e) => return problem("schema", "$", e.to_string()),
    };
    if d.id != id {
        return problem("id", "id", format!("body id {:?} differs from the URL id {id:?}", d.id));
    }
    persist(&st, id, move |_| d).await
}

/// One panel added or replaced (by `query.id`); the dashboard is created if it does not exist.
pub async fn save_panel(State(st): State<AppState>, Path((id, panel_id)): Path<(String, String)>, body: String) -> Response {
    let panel: engine::dashboards::Panel = match serde_json::from_str(&body) {
        Ok(p) => p,
        Err(e) => return problem("schema", "$", e.to_string()),
    };
    if panel.query.get("id").and_then(|v| v.as_str()) != Some(panel_id.as_str()) {
        return problem("id", "query.id", format!("the panel's query.id must equal the URL panel id {panel_id:?}"));
    }
    persist(&st, id.clone(), move |current| {
        let mut d = current.cloned().unwrap_or_else(|| engine::dashboards::Dashboard {
            id: id.clone(),
            title: id.clone(),
            vars: Default::default(),
            panels: vec![],
        });
        match d.panels.iter_mut().find(|p| p.query.get("id") == panel.query.get("id")) {
            Some(slot) => *slot = panel,
            None => d.panels.push(panel),
        }
        d
    })
    .await
}

/// Builds dashboard `id`'s new state from its current one (`None` if new), validates it, writes
/// `<dashboards dir>/<id>.yaml` and serves it. One write lock spans the read, the file write and
/// the in-memory replace: concurrent saves are serialised, none is lost, and readers never see
/// memory and file disagree.
async fn persist(
    st: &AppState,
    id: String,
    next: impl FnOnce(Option<&engine::dashboards::Dashboard>) -> engine::dashboards::Dashboard + Send + 'static,
) -> Response {
    let dir = st.node.cfg.dashboards.dir.clone();
    let (ds, node, repo) = (st.dashboards.clone(), st.node.clone(), st.repo.clone());
    let saved = tokio::task::spawn_blocking(move || -> Result<(engine::dashboards::Dashboard, std::path::PathBuf), SaveError> {
        let mut ds = ds.write().unwrap_or_else(|e| e.into_inner());
        // Not loaded at start: its file may have appeared since; build on it, never over it.
        let fresh = match ds.iter().any(|x| x.id == id) {
            true => None,
            false => engine::dashboards::read(&dir, &id),
        };
        let d = next(ds.iter().find(|x| x.id == id).or(fresh.as_ref()));
        let path = engine::dashboards::save(&dir, &d)?;
        match ds.iter_mut().find(|x| x.id == d.id) {
            Some(slot) => *slot = d.clone(),
            None => ds.push(d.clone()),
        }
        node.set_materialized(engine::dashboards::materialized(&ds));
        // The file is saved either way; a failed commit only costs this change its history.
        if let Some(r) = repo
            && let Err(e) = r.commit(&[&path], &format!("dashboard {} saved", d.id))
        {
            tracing::warn!(dashboard = %d.id, "committing the dashboard failed: {e:#}");
        }
        Ok((d, path))
    })
    .await;
    match saved {
        Ok(Ok((d, path))) => {
            tracing::info!(dashboard = %d.id, file = %path.display(), "dashboard saved");
            Json(to_api(&d)).into_response()
        }
        Ok(Err(SaveError::Invalid(ps))) => bad(ps),
        Ok(Err(SaveError::Io(e))) => (StatusCode::INTERNAL_SERVER_ERROR, format!("saving the dashboard failed: {e:#}\n")).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

async fn admit(st: &AppState, rows: anyhow::Result<Rows>, ok: StatusCode) -> Response {
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e:#}\n")).into_response(),
    };
    match st.node.ingest(rows).await {
        Ok(()) => ok.into_response(),
        Err(IngestError::Overloaded) => (StatusCode::TOO_MANY_REQUESTS, "ingest arena full; retry later\n").into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

fn hdr(h: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

/// Decoding a body (decompress, parse, build rows) can take many times its size in memory and
/// CPU, so it runs off the async workers and at most one per CPU at a time (security #74).
async fn decode(f: impl FnOnce() -> anyhow::Result<Rows> + Send + 'static) -> anyhow::Result<Rows> {
    static DECODES: std::sync::LazyLock<tokio::sync::Semaphore> =
        std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(std::thread::available_parallelism().map_or(2, |n| n.get())));
    let _permit = DECODES.acquire().await?;
    tokio::task::spawn_blocking(f).await?
}

/// The `Content-Encoding` and `Content-Type` of a request, owned for [`decode`].
fn encodings(h: &HeaderMap) -> (Option<String>, Option<String>) {
    (hdr(h, header::CONTENT_ENCODING).map(String::from), hdr(h, header::CONTENT_TYPE).map(String::from))
}

pub async fn prom_remote_write(State(st): State<AppState>, body: Bytes) -> Response {
    let (t, r) = (st.node.cfg.node.tenant.clone(), st.node.cfg.node.region.clone());
    admit(&st, decode(move || receivers::prom_remote_write(&body, &t, &r)).await, StatusCode::NO_CONTENT).await
}

pub async fn otlp_metrics(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let (t, r) = (st.node.cfg.node.tenant.clone(), st.node.cfg.node.region.clone());
    let (enc, ct) = encodings(&headers);
    let rows = decode(move || {
        let (rows, skipped) = receivers::otlp_metrics(ct.as_deref(), &receivers::decompress(enc.as_deref(), &body)?, &t, &r)?;
        if skipped > 0 {
            tracing::debug!(skipped, "OTLP points skipped (delta temporality / exponential histogram)");
        }
        Ok(rows)
    });
    admit(&st, rows.await, StatusCode::OK).await
}

pub async fn otlp_traces(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let (enc, ct) = encodings(&headers);
    let rows = decode(move || receivers::otlp_traces(ct.as_deref(), &receivers::decompress(enc.as_deref(), &body)?));
    admit(&st, rows.await, StatusCode::OK).await
}

pub async fn otlp_logs(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let (enc, ct) = encodings(&headers);
    let rows = decode(move || receivers::otlp_logs(ct.as_deref(), &receivers::decompress(enc.as_deref(), &body)?));
    admit(&st, rows.await, StatusCode::OK).await
}

pub async fn loki_push(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let (enc, _) = encodings(&headers);
    admit(&st, decode(move || receivers::loki_push(&receivers::decompress(enc.as_deref(), &body)?)).await, StatusCode::NO_CONTENT).await
}

/// MCP over streamable HTTP (SPEC §10): one JSON-RPC message in, one JSON response out (`202`
/// for a notification). Tool calls run in-process through the same router with the caller's
/// `Authorization`, so they get the API's validation and that token's scopes.
pub async fn mcp_http(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let rpc_error =
        |code: i64, message: &str| Json(serde_json::json!({"jsonrpc": "2.0", "id": null, "error": {"code": code, "message": message}}));
    let msg: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return rpc_error(-32700, "parse error").into_response(),
    };
    if !msg.is_object() {
        return rpc_error(-32600, "one JSON-RPC message per request (batches are not supported)").into_response();
    }
    let auth = hdr(&headers, header::AUTHORIZATION).map(String::from);
    let scopes = st.scopes(auth.as_deref());
    let backend = crate::Local { app: crate::app(st.clone()), auth };
    match crate::mcp::handle(&backend, &msg, scopes.as_deref()).await {
        Some(r) => Json(r).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// No server-initiated stream: `405`, which the streamable HTTP transport allows for `GET`.
pub async fn mcp_http_stream() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")], "this server sends no event stream; POST JSON-RPC messages\n")
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(body: &str) -> Vec<String> {
        let ps = engine::Node::parse_and_validate(body, engine::node::now_ms()).err().unwrap_or_default();
        query_problems(body, ps).problems.into_iter().map(|p| format!("{} {}: {}", p.code, p.path, p.message)).collect()
    }

    #[test]
    fn a_body_that_is_not_json_says_what_a_body_is() {
        let m = messages("query=up");
        assert_eq!(m.len(), 1);
        assert!(
            m[0].starts_with("schema $: ") && m[0].ends_with("the body must be a TQS JSON document (see docs/examples/query-cookbook.md)"),
            "{m:?}"
        );
        // JSON with a wrong shape: the problem's own path and message are enough.
        let m = messages(r#"{"tqs":"3","id":"x"}"#);
        assert!(!m[0].contains("must be a TQS JSON document"), "{m:?}");
    }
}
