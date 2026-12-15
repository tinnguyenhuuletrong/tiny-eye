//! OTLP/gRPC receiver (SPEC §5.1). It shares row conversion and admission with OTLP/HTTP, so
//! both transports store identical rows.
//! Status codes follow the OTLP specification. A full arena is `UNAVAILABLE`, which exporters
//! always retry; `RESOURCE_EXHAUSTED` is retried only with a RetryInfo detail.

use crate::api::Scope;
use crate::{AppState, receivers};
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use engine::{IngestError, Rows};
use opentelemetry_proto::tonic::collector::logs::v1::logs_service_server::{LogsService, LogsServiceServer};
use opentelemetry_proto::tonic::collector::logs::v1::{ExportLogsServiceRequest, ExportLogsServiceResponse};
use opentelemetry_proto::tonic::collector::metrics::v1::metrics_service_server::{MetricsService, MetricsServiceServer};
use opentelemetry_proto::tonic::collector::metrics::v1::{
    ExportMetricsPartialSuccess, ExportMetricsServiceRequest, ExportMetricsServiceResponse,
};
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_server::{TraceService, TraceServiceServer};
use opentelemetry_proto::tonic::collector::trace::v1::{ExportTraceServiceRequest, ExportTraceServiceResponse};
use tonic::codec::CompressionEncoding;
use tonic::{Status, async_trait};

#[derive(Clone)]
struct Otlp(AppState);

fn internal(e: anyhow::Error) -> Status {
    Status::internal(format!("{e:#}"))
}

impl Otlp {
    async fn admit(&self, rows: Rows) -> Result<(), Status> {
        match self.0.node.ingest(rows).await {
            Ok(()) => Ok(()),
            Err(IngestError::Overloaded) => Err(Status::unavailable("ingest arena full; retry later")),
            Err(e) => Err(Status::internal(e.to_string())),
        }
    }
}

#[async_trait]
impl MetricsService for Otlp {
    async fn export(
        &self,
        req: tonic::Request<ExportMetricsServiceRequest>,
    ) -> Result<tonic::Response<ExportMetricsServiceResponse>, Status> {
        let (t, r) = (self.0.node.cfg.node.tenant.clone(), self.0.node.cfg.node.region.clone());
        let req = req.into_inner();
        let (rows, skipped) = receivers::bounded(move || receivers::metrics_rows(&req, &t, &r)).await.map_err(internal)?;
        self.admit(rows).await?;
        let partial_success = (skipped > 0).then(|| ExportMetricsPartialSuccess {
            rejected_data_points: skipped as i64,
            error_message: "delta temporality and exponential histograms are not stored; export cumulative temporality".into(),
        });
        Ok(tonic::Response::new(ExportMetricsServiceResponse { partial_success }))
    }
}

#[async_trait]
impl TraceService for Otlp {
    async fn export(&self, req: tonic::Request<ExportTraceServiceRequest>) -> Result<tonic::Response<ExportTraceServiceResponse>, Status> {
        let req = req.into_inner();
        self.admit(receivers::bounded(move || receivers::traces_rows(&req)).await.map_err(internal)?).await?;
        Ok(tonic::Response::new(ExportTraceServiceResponse { partial_success: None }))
    }
}

#[async_trait]
impl LogsService for Otlp {
    async fn export(&self, req: tonic::Request<ExportLogsServiceRequest>) -> Result<tonic::Response<ExportLogsServiceResponse>, Status> {
        let req = req.into_inner();
        self.admit(receivers::bounded(move || receivers::logs_rows(&req)).await.map_err(internal)?).await?;
        Ok(tonic::Response::new(ExportLogsServiceResponse { partial_success: None }))
    }
}

/// Same tokens as HTTP. Failures are gRPC statuses, not HTTP codes.
async fn auth(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let header = req.headers().get(axum::http::header::AUTHORIZATION).and_then(|h| h.to_str().ok());
    let status = match st.caller(header) {
        c if c.allows(Scope::Ingest) => return next.run(req).await,
        crate::Caller::Unknown => Status::unauthenticated("missing or unknown bearer token"),
        _ => Status::permission_denied("this token lacks the ingest scope"),
    };
    status.into_http::<axum::body::Body>().into_response()
}

pub fn app(state: AppState) -> axum::Router {
    let svc = Otlp(state.clone());
    let max = crate::BODY_LIMIT;
    tonic::service::Routes::new(
        MetricsServiceServer::new(svc.clone()).accept_compressed(CompressionEncoding::Gzip).max_decoding_message_size(max),
    )
    .add_service(TraceServiceServer::new(svc.clone()).accept_compressed(CompressionEncoding::Gzip).max_decoding_message_size(max))
    .add_service(LogsServiceServer::new(svc).accept_compressed(CompressionEncoding::Gzip).max_decoding_message_size(max))
    .into_axum_router()
    .layer(axum::middleware::from_fn_with_state(state, auth))
}
