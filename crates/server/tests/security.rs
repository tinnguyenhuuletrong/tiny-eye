//! Security regressions found by the 2026-12 audit, each as a request against the whole app
//! (auth off, the default): a browser page on another site must not reach the API (#69).

#![allow(clippy::unwrap_used)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use engine::{Config, Node};
use tower::ServiceExt;

async fn app(dir: &std::path::Path) -> axum::Router {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let d = dir.display();
    let yaml = format!(
        "duckdb: {{ extension_dir: {} }}\nstorage: {{ url: {d}/o }}\ncatalog: {{ url: {d}/c.ducklake }}\ningest: {{ wal_dir: {d}/w }}\nfleet: {{ dir: {d}/fleet }}\nmaterialize: {{ path: {d}/mat.duckdb }}\n",
        root.join(".tools/duckdb_ext").display()
    );
    let node = Node::open(Config::from_layers(Some(&yaml), &[]).unwrap()).await.unwrap();
    server::app(server::AppState::new(node, vec![]).unwrap())
}

async fn send(app: &axum::Router, method: &str, path: &str, headers: &[(&str, &str)]) -> axum::response::Response {
    let mut r = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    app.clone().oneshot(r.body(Body::empty()).unwrap()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_on_another_site_cannot_use_the_api() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    // DNS rebinding: the page's own name now points at 127.0.0.1, so the browser sends it as Host.
    let rebound = send(&app, "GET", "/api/v1/catalog", &[("host", "evil.example:7070")]).await;
    assert_eq!(rebound.status(), StatusCode::FORBIDDEN, "auth off: a DNS name that is not ours is refused");
    for host in ["127.0.0.1:7070", "localhost:7070", "[::1]:7070", "10.0.0.5:7070"] {
        assert_eq!(send(&app, "GET", "/api/v1/catalog", &[("host", host)]).await.status(), StatusCode::OK, "{host}");
    }
    // A cross-site form/no-cors POST carries the page's Origin.
    let cross = send(&app, "POST", "/api/v1/write", &[("host", "127.0.0.1:7070"), ("origin", "https://evil.example")]).await;
    assert_eq!(cross.status(), StatusCode::FORBIDDEN, "cross-site POST to ingest is refused");
    let same = send(&app, "POST", "/api/v1/query", &[("host", "10.0.0.5:7070"), ("origin", "http://10.0.0.5:7070")]).await;
    assert_ne!(same.status(), StatusCode::FORBIDDEN, "the UI served from the node's own address may call it");
    // Public routes answer any origin (OAuth discovery and token endpoints serve browser clients).
    let public = send(&app, "GET", "/healthz", &[("host", "evil.example"), ("origin", "https://client.example")]).await;
    assert_eq!(public.status(), StatusCode::OK);
    // The UI cannot be framed by another site (clickjacking).
    let ui = send(&app, "GET", "/", &[("host", "127.0.0.1:7070")]).await;
    assert_eq!(ui.headers().get("x-frame-options").map(|v| v.to_str().unwrap()), Some("DENY"));
    assert!(ui.headers().get("content-security-policy").is_some_and(|v| v.to_str().unwrap().contains("frame-ancestors 'none'")));
}
