//! MCP over streamable HTTP (`POST /mcp`) against a running node: the handshake, tools listed by
//! token scope, the shortcut tools on ingested telemetry, save_panel writing the YAML file,
//! resources, and the transport's guards (auth, Origin, notifications, GET).

#![allow(clippy::unwrap_used)]

use engine::{Config, Node};
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue, any_value};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;
use serde_json::{Value, json};
use server::api::Scope;
use std::sync::Arc;

const TRACE: &str = "5b8efff798038103d269b633813fc60c";

struct Node1 {
    url: String,
    dash_dir: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

async fn start() -> Node1 {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = tempfile::tempdir().unwrap();
    let dash_dir = dir.path().join("dashboards");
    std::fs::create_dir_all(&dash_dir).unwrap();
    std::fs::copy(root.join("examples/demo/dashboards/shop.yaml"), dash_dir.join("shop.yaml")).unwrap();
    let d = dir.path().display();
    let yaml = format!(
        "duckdb: {{ extension_dir: {} }}\nstorage: {{ url: {d}/o }}\ncatalog: {{ url: {d}/c.ducklake }}\ningest: {{ wal_dir: {d}/w }}\nfleet: {{ dir: {d}/fleet }}\nmaterialize: {{ path: {d}/mat.duckdb }}\ndashboards: {{ dir: {} }}\nserver: {{ public_url: \"https://te.example.com\" }}\n",
        root.join(".tools/duckdb_ext").display(),
        dash_dir.display()
    );
    let cfg = Config::from_layers(Some(&yaml), &[]).unwrap();
    let dashboards = engine::dashboards::load(&cfg.dashboards.dir).unwrap();
    let node = Node::open(cfg).await.unwrap();
    let mut state = server::AppState::new(node, dashboards).unwrap();
    let tokens = [("i-token", Scope::Ingest), ("q-token", Scope::Query), ("a-token", Scope::Admin)];
    state.tokens = Arc::new(tokens.iter().map(|(t, s)| (t.to_string(), vec![*s])).collect());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, server::app(state)).await.unwrap() });
    Node1 { url, dash_dir, _dir: dir }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).build().into()
}

/// POST /mcp; returns the status and the body (JSON, or Null when empty).
fn post(url: &str, token: Option<&str>, origin: Option<&str>, msg: &Value) -> (u16, Value) {
    let mut r = agent().post(&format!("{url}/mcp")).header("Content-Type", "application/json");
    if let Some(t) = token {
        r = r.header("Authorization", &format!("Bearer {t}"));
    }
    if let Some(o) = origin {
        r = r.header("Origin", o);
    }
    let mut resp = r.send(msg.to_string()).unwrap();
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn rpc(url: &str, token: &str, method: &str, params: Value) -> Value {
    let (s, v) = post(url, Some(token), None, &json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}));
    assert_eq!(s, 200, "{method}: {v}");
    assert_eq!(v["id"], 7);
    v
}

fn call(url: &str, token: &str, tool: &str, args: Value) -> (bool, String) {
    let v = rpc(url, token, "tools/call", json!({"name": tool, "arguments": args}));
    let r = &v["result"];
    assert!(r.is_object(), "{tool}: {v}");
    (r["isError"].as_bool().unwrap(), r["content"][0]["text"].as_str().unwrap().to_string())
}

fn now_ns() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
}

/// One span and one error log line of `TRACE`, sent as OTLP/HTTP protobuf.
fn ingest(url: &str) {
    let ns = now_ns();
    let res = Some(Resource {
        attributes: vec![KeyValue {
            key: "service.name".into(),
            value: Some(AnyValue { value: Some(any_value::Value::StringValue("mcp-svc".into())) }),
            ..Default::default()
        }],
        ..Default::default()
    });
    let tid = (0..16).map(|i| u8::from_str_radix(&TRACE[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<_>>();
    let spans = ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: res.clone(),
            scope_spans: vec![ScopeSpans {
                spans: vec![Span {
                    trace_id: tid.clone(),
                    span_id: vec![1, 2, 3, 4, 5, 6, 7, 8],
                    name: "POST /pay".into(),
                    start_time_unix_nano: ns - 3_000_000,
                    end_time_unix_nano: ns,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }],
    };
    let logs = ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: res,
            scope_logs: vec![ScopeLogs {
                log_records: vec![LogRecord {
                    time_unix_nano: ns,
                    severity_number: 17,
                    body: Some(AnyValue { value: Some(any_value::Value::StringValue("card provider timeout".into())) }),
                    trace_id: tid,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }],
    };
    for (path, body) in [("/v1/traces", spans.encode_to_vec()), ("/v1/logs", logs.encode_to_vec())] {
        let r = agent()
            .post(&format!("{url}{path}"))
            .header("Authorization", "Bearer i-token")
            .header("Content-Type", "application/x-protobuf")
            .send(&body[..])
            .unwrap();
        assert_eq!(r.status().as_u16(), 200, "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_works_over_http() {
    let n = start().await;
    let (url, dash_dir) = (n.url.clone(), n.dash_dir.clone());
    tokio::task::spawn_blocking(move || {
        ingest(&url);

        let init = rpc(&url, "q-token", "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}));
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(init["result"]["instructions"].as_str().unwrap().contains("discover_telemetry_catalog"));
        assert!(init["result"]["capabilities"]["resources"].is_object());

        // Tools by scope: a query token does not see save_panel, an admin token does.
        let names = |token: &str| -> Vec<String> {
            rpc(&url, token, "tools/list", json!({}))["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
        };
        let q = names("q-token");
        for t in ["discover_telemetry_catalog", "run_tqs", "validate_tqs", "get_trace_waterfall", "search_logs", "list_dashboards", "get_dashboard"] {
            assert!(q.contains(&t.to_string()), "{t} missing from {q:?}");
        }
        assert!(!q.contains(&"save_panel".to_string()));
        assert!(names("a-token").contains(&"save_panel".to_string()));

        // Shortcuts on the ingested telemetry.
        let (err, text) = call(&url, "q-token", "get_trace_waterfall", json!({"trace_id": TRACE}));
        assert!(!err && text.starts_with("<data status=\"200\">") && text.contains("POST /pay"), "{text}");
        let (err, text) = call(&url, "q-token", "search_logs", json!({"text": "provider", "min_severity": 17, "service": "mcp-svc"}));
        assert!(!err && text.contains("card provider timeout"), "{text}");
        let (err, text) = call(&url, "q-token", "search_logs", json!({}));
        assert!(!err && text.contains("card provider timeout"), "no filters at all is a valid search: {text}");
        let (err, text) = call(&url, "q-token", "search_logs", json!({"text": "nothing like this"}));
        assert!(!err && !text.contains("card provider"), "{text}");
        // The API's validation reaches the agent as a tool error with the problem's path.
        let (err, text) = call(&url, "q-token", "run_tqs", json!({"tqs": "3", "id": "x", "kind": "timeseries"}));
        assert!(err && text.starts_with("<data status=\"400\">"), "{text}");
        let (err, text) = call(&url, "q-token", "get_dashboard", json!({"id": "../etc"}));
        assert!(err && text.contains("must be 1 to 128"), "{text}");

        // MCP Apps: the result tools point at the view, which the resource serves, and their
        // answers carry the data for it. A binary built without the web UI advertises no view.
        let tools = rpc(&url, "q-token", "tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
        let meta = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap()["_meta"].clone();
        let raw = json!({"name": "get_trace_waterfall", "arguments": {"trace_id": TRACE}});
        let result = rpc(&url, "q-token", "tools/call", raw)["result"].clone();
        let view = rpc(&url, "q-token", "resources/read", json!({"uri": server::mcp::APP_URI}));
        if let Some(html) = server::mcp::app_html() {
            for t in ["run_tqs", "get_trace_waterfall", "search_logs", "get_dashboard"] {
                assert_eq!(meta(t)["ui"]["resourceUri"], server::mcp::APP_URI, "{t}");
                assert_eq!(meta(t)["ui/resourceUri"], server::mcp::APP_URI, "{t}");
            }
            for t in ["validate_tqs", "discover_telemetry_catalog", "list_dashboards"] {
                assert!(meta(t).is_null(), "{t} has nothing to draw");
            }
            let content = &view["result"]["contents"][0];
            assert_eq!(content["mimeType"], "text/html;profile=mcp-app");
            assert_eq!(content["text"].as_str().unwrap(), html);
            assert!(html.contains("ui/initialize") && !html.contains(" src=") && !html.contains("stylesheet"), "one self-contained page");
            assert!(result["_meta"]["tiny-eye/data"]["rows"].as_array().unwrap().iter().any(|r| r["span_name"] == "POST /pay"), "{result}");
            assert_eq!(result["_meta"]["tiny-eye/query"]["kind"], "trace", "the shortcut's TQS document, for the view to draw");
            assert!(result.get("structuredContent").is_none(), "telemetry reaches the model only inside the <data> block");
            let d = rpc(&url, "q-token", "tools/call", json!({"name": "get_dashboard", "arguments": {"id": "shop"}}))["result"].clone();
            assert_eq!(d["_meta"]["tiny-eye/data"]["id"], "shop");
            let e = rpc(&url, "q-token", "tools/call", json!({"name": "run_tqs", "arguments": {"tqs": "3", "id": "x", "kind": "timeseries"}}))["result"].clone();
            assert!(e["isError"] == true && e.get("_meta").is_none(), "an error is for the model, not the view");
        } else {
            assert!(tools.iter().all(|t| t.get("_meta").is_none()));
            assert!(result.get("_meta").is_none());
            assert_eq!(view["error"]["code"], -32002);
        }

        // save_panel: refused to a query token (not even listed), done for an admin token.
        let panel = json!({"ui": {"display": "logs"}, "query": {"tqs": "3", "id": "pay-errors", "kind": "log_search", "time": {"from": "-15m"},
                           "search": {"logs": [{"field": "severity_number", "op": ">=", "value": 17}]}, "limit": 20}});
        let v = rpc(&url, "q-token", "tools/call", json!({"name": "save_panel", "arguments": {"id": "shop", "panel_id": "pay-errors", "panel": panel}}));
        assert_eq!(v["error"]["code"], -32602, "{v}");
        let (err, text) = call(&url, "a-token", "save_panel", json!({"id": "shop", "panel_id": "pay-errors", "panel": panel}));
        assert!(!err, "{text}");
        assert!(std::fs::read_to_string(dash_dir.join("shop.yaml")).unwrap().contains("pay-errors"), "the YAML file has the panel");
        let (_, again) = call(&url, "a-token", "save_panel", json!({"id": "shop", "panel_id": "pay-errors", "panel": panel}));
        let count = |t: &str| t.matches("\"pay-errors\"").count();
        assert_eq!(count(&again), 1, "saving again replaces the panel");
        let (err, text) = call(&url, "a-token", "save_panel", json!({"id": "new-board", "panel_id": "other-id", "panel": panel}));
        assert!(err && text.contains("query.id"), "the panel id must match: {text}");
        let (err, _) = call(&url, "a-token", "save_panel", json!({"id": "new-board", "panel_id": "pay-errors", "panel": panel}));
        assert!(!err, "a new dashboard is created");
        assert!(dash_dir.join("new-board.yaml").exists());

        // A dashboard file that appeared after the start (a `git pull`): the panel is added to
        // it, never written over it.
        let mut late = std::fs::read_to_string(dash_dir.join("shop.yaml")).unwrap();
        late = late.replacen("id: shop", "id: late", 1);
        std::fs::write(dash_dir.join("late.yaml"), &late).unwrap();
        let before = serde_norway::from_str::<Value>(&late).unwrap()["panels"].as_array().unwrap().len();
        let (err, text) = call(&url, "a-token", "save_panel", json!({"id": "late", "panel_id": "late-errors", "panel": {
            "ui": panel["ui"], "query": {"tqs": "3", "id": "late-errors", "kind": "log_search", "time": {"from": "-15m"}, "limit": 5}}}));
        assert!(!err, "{text}");
        let after = serde_norway::from_str::<Value>(&std::fs::read_to_string(dash_dir.join("late.yaml")).unwrap()).unwrap();
        assert_eq!(after["panels"].as_array().unwrap().len(), before + 1, "the file's {before} panels are kept");

        // Resources: the docs and every dashboard.
        let res = rpc(&url, "q-token", "resources/list", json!({}));
        let uris: Vec<&str> = res["result"]["resources"].as_array().unwrap().iter().map(|r| r["uri"].as_str().unwrap()).collect();
        assert!(uris.contains(&"tiny-eye://docs/query-cookbook") && uris.contains(&"tiny-eye://dashboards/shop"), "{uris:?}");
        let doc = rpc(&url, "q-token", "resources/read", json!({"uri": "tiny-eye://docs/tqs-reference"}));
        assert!(doc["result"]["contents"][0]["text"].as_str().unwrap().contains("TQS"));
        let dash = rpc(&url, "q-token", "resources/read", json!({"uri": "tiny-eye://dashboards/shop"}));
        assert!(dash["result"]["contents"][0]["text"].as_str().unwrap().contains("pay-errors"));
        let missing = rpc(&url, "q-token", "resources/read", json!({"uri": "tiny-eye://dashboards/nope"}));
        assert_eq!(missing["error"]["code"], -32002);

        // Transport guards.
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        assert_eq!(post(&url, None, None, &ping).0, 401, "no token");
        assert_eq!(post(&url, Some("i-token"), None, &ping).0, 403, "an ingest token cannot read");
        assert_eq!(post(&url, Some("q-token"), Some("https://evil.example"), &ping).0, 403, "a foreign Origin");
        assert_eq!(post(&url, Some("q-token"), Some("http://localhost:6274"), &ping).0, 200, "a loopback tool (MCP Inspector)");
        assert_eq!(post(&url, Some("q-token"), Some("https://te.example.com"), &ping).0, 200, "the node's public_url");
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert_eq!(post(&url, Some("q-token"), None, &note), (202, Value::Null));
        let (s, v) = post(&url, Some("q-token"), None, &json!([ping]));
        assert_eq!((s, v["error"]["code"].clone()), (200, json!(-32600)), "batches");
        let get = agent().get(&format!("{url}/mcp")).header("Authorization", "Bearer q-token").call().unwrap();
        assert_eq!(get.status().as_u16(), 405);
    })
    .await
    .unwrap();
}
