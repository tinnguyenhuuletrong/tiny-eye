//! OTLP over gRPC, through a real tonic client: metrics, traces and logs sent over gRPC (gzip
//! included) are stored and answered like OTLP/HTTP; skipped points come back in
//! `partial_success`; tokens map to gRPC statuses.

#![allow(clippy::unwrap_used)]

use engine::{Config, Node};
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::logs::v1::logs_service_client::LogsServiceClient;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::metrics_service_client::MetricsServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue, any_value};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::metrics::v1::{
    AggregationTemporality, Gauge, Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics, Sum, metric, number_data_point,
};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use server::api::Scope;
use std::sync::Arc;
use tonic::Code;
use tonic::codec::CompressionEncoding;

const TRACE_ID: [u8; 16] = [0x5b, 0x8e, 0xff, 0xf7, 0x98, 0x03, 0x81, 0x03, 0xd2, 0x69, 0xb6, 0x33, 0x81, 0x3f, 0xc6, 0x0c];

/// A node with an OTLP/gRPC listener on a free port; returns the node and the gRPC URL.
async fn start(dir: &std::path::Path, tokens: &[(&str, Scope)]) -> (Arc<Node>, String) {
    start_with(dir, tokens, "").await
}

/// [`start`] with extra `ingest` keys (YAML flow mapping entries).
async fn start_with(dir: &std::path::Path, tokens: &[(&str, Scope)], extra: &str) -> (Arc<Node>, String) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let d = dir.display();
    let yaml = format!(
        "duckdb: {{ extension_dir: {} }}\nstorage: {{ url: {d}/o }}\ncatalog: {{ url: {d}/c.ducklake }}\ningest: {{ wal_dir: {d}/w, {extra} }}\nfleet: {{ dir: {d}/fleet }}\nmaterialize: {{ path: {d}/mat.duckdb }}\ndashboards: {{ dir: {d}/dash }}\n",
        root.join(".tools/duckdb_ext").display(),
    );
    let node = Node::open(Config::from_layers(Some(&yaml), &[]).unwrap()).await.unwrap();
    let mut state = server::AppState::new(node.clone(), vec![]).unwrap();
    state.tokens = Arc::new(tokens.iter().map(|(t, s)| (t.to_string(), vec![*s])).collect());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, server::grpc::app(state)).await.unwrap() });
    (node, url)
}

fn now_ns() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
}

fn kv(k: &str, v: &str) -> KeyValue {
    KeyValue { key: k.into(), value: Some(AnyValue { value: Some(any_value::Value::StringValue(v.into())) }), ..Default::default() }
}

fn resource() -> Option<Resource> {
    Some(Resource { attributes: vec![kv("service.name", "grpc-svc")], ..Default::default() })
}

fn point(ns: u64, v: f64) -> NumberDataPoint {
    NumberDataPoint { time_unix_nano: ns, value: Some(number_data_point::Value::AsDouble(v)), ..Default::default() }
}

/// One gauge (stored) and one delta sum (skipped: tiny-eye stores cumulative temporality only).
fn metrics(ns: u64) -> ExportMetricsServiceRequest {
    let gauge = Metric {
        name: "grpc_gauge".into(),
        data: Some(metric::Data::Gauge(Gauge { data_points: vec![point(ns, 42.0)] })),
        ..Default::default()
    };
    let delta = Metric {
        name: "grpc_delta".into(),
        data: Some(metric::Data::Sum(Sum {
            data_points: vec![point(ns, 1.0)],
            aggregation_temporality: AggregationTemporality::Delta as i32,
            is_monotonic: true,
        })),
        ..Default::default()
    };
    ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: resource(),
            scope_metrics: vec![ScopeMetrics { metrics: vec![gauge, delta], ..Default::default() }],
            ..Default::default()
        }],
    }
}

fn traces(ns: u64) -> ExportTraceServiceRequest {
    let span = Span {
        trace_id: TRACE_ID.to_vec(),
        span_id: vec![1, 2, 3, 4, 5, 6, 7, 8],
        name: "GET /grpc".into(),
        start_time_unix_nano: ns - 5_000_000,
        end_time_unix_nano: ns,
        ..Default::default()
    };
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: resource(),
            scope_spans: vec![ScopeSpans { spans: vec![span], ..Default::default() }],
            ..Default::default()
        }],
    }
}

fn logs(ns: u64) -> ExportLogsServiceRequest {
    let rec = LogRecord {
        time_unix_nano: ns,
        severity_number: 17,
        body: Some(AnyValue { value: Some(any_value::Value::StringValue("payment timeout over grpc".into())) }),
        ..Default::default()
    };
    ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: resource(),
            scope_logs: vec![ScopeLogs { log_records: vec![rec], ..Default::default() }],
            ..Default::default()
        }],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metrics_traces_and_logs_over_grpc_are_queryable() {
    let dir = tempfile::tempdir().unwrap();
    let (node, url) = start(dir.path(), &[]).await;
    let ns = now_ns();

    let mut m = MetricsServiceClient::connect(url.clone()).await.unwrap().send_compressed(CompressionEncoding::Gzip);
    let resp = m.export(metrics(ns)).await.unwrap().into_inner();
    let partial = resp.partial_success.expect("the delta sum is reported");
    assert_eq!(partial.rejected_data_points, 1);
    assert!(partial.error_message.contains("cumulative"), "{}", partial.error_message);

    let resp = TraceServiceClient::connect(url.clone()).await.unwrap().export(traces(ns)).await.unwrap().into_inner();
    assert!(resp.partial_success.is_none());
    let resp = LogsServiceClient::connect(url.clone()).await.unwrap().export(logs(ns)).await.unwrap().into_inner();
    assert!(resp.partial_success.is_none());

    let q = |doc: &str| {
        let (node, doc) = (node.clone(), doc.to_string());
        async move { node.query(&doc).await.unwrap_or_else(|e| panic!("{doc}: {e:?}")) }
    };
    let o = q(r#"{"tqs":"3","id":"g","kind":"timeseries","time":{"from":"-5m","step":"1m"},
                  "queries":[{"name":"a","metric":"grpc_gauge","fn":{"op":"last"}}]}"#)
    .await;
    assert_eq!(o.series.len(), 1, "{o:?}");
    assert_eq!(o.series[0].labels.get("job").map(String::as_str), Some("grpc-svc"));
    assert_eq!(o.series[0].points.last().unwrap().1, 42.0);
    let o = q(r#"{"tqs":"3","id":"d","kind":"timeseries","time":{"from":"-5m","step":"1m"},
                  "queries":[{"name":"a","metric":"grpc_delta_total","fn":{"op":"last"}}]}"#)
    .await;
    assert!(o.series.is_empty(), "the skipped delta sum is not stored: {o:?}");

    let o = q(r#"{"tqs":"3","id":"t","kind":"trace","trace_id":"5b8efff798038103d269b633813fc60c","time":{"from":"-1h"}}"#).await;
    assert_eq!(o.rows.len(), 1, "{o:?}");
    assert_eq!(o.rows[0]["span_name"], "GET /grpc");

    let o = q(r#"{"tqs":"3","id":"l","kind":"log_search","time":{"from":"-15m"},
                  "search":{"logs":[{"field":"body","op":"contains","value":"over grpc"}]},"limit":10}"#)
    .await;
    assert_eq!(o.rows.len(), 1, "{o:?}");
    assert_eq!(o.rows[0]["service_name"], "grpc-svc");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tokens_map_to_grpc_statuses() {
    let dir = tempfile::tempdir().unwrap();
    let (_node, url) = start(dir.path(), &[("i-token", Scope::Ingest), ("q-token", Scope::Query), ("a-token", Scope::Admin)]).await;
    let send = |token: Option<&'static str>| {
        let url = url.clone();
        async move {
            let mut req = tonic::Request::new(logs(now_ns()));
            if let Some(t) = token {
                req.metadata_mut().insert("authorization", format!("Bearer {t}").parse().unwrap());
            }
            LogsServiceClient::connect(url).await.unwrap().export(req).await.map(|_| ()).map_err(|s| s.code())
        }
    };
    assert_eq!(send(None).await, Err(Code::Unauthenticated), "no token");
    assert_eq!(send(Some("nope")).await, Err(Code::Unauthenticated), "unknown token");
    assert_eq!(send(Some("q-token")).await, Err(Code::PermissionDenied), "query scope cannot ingest");
    assert_eq!(send(Some("i-token")).await, Ok(()));
    assert_eq!(send(Some("a-token")).await, Ok(()), "admin grants every scope");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_arena_is_unavailable_which_exporters_retry() {
    let dir = tempfile::tempdir().unwrap();
    let (_node, url) = start_with(dir.path(), &[], "arena_limit: 1B").await;
    let err = LogsServiceClient::connect(url).await.unwrap().export(logs(now_ns())).await.unwrap_err();
    // RESOURCE_EXHAUSTED without RetryInfo would make OTel exporters drop the batch for good.
    assert_eq!(err.code(), Code::Unavailable, "{err:?}");
    assert!(err.message().contains("retry later"));
}
