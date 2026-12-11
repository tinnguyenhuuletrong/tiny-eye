// OpenTelemetry setup, imported first by server.ts. Everything goes to tiny-eye over OTLP,
// protobuf over HTTP (/v1/traces, /v1/metrics, /v1/logs on :7070) or gRPC (:4317), chosen by
// the standard OTEL_EXPORTER_OTLP_PROTOCOL (`http/protobuf` or `grpc`; launch.ts runs one
// service on each, so the demo exercises both transports).
// OTEL_EXPORTER_OTLP_ENDPOINT defaults to tiny-eye's port for that protocol on 127.0.0.1;
// OTEL_SERVICE_NAME is set per process by launch.ts.
// No auto-instrumentation: Bun.serve does not go through node:http, so server.ts emits its own
// server/client spans and the http.server.request.duration metric.

import { OTLPLogExporter as GrpcLogs } from "@opentelemetry/exporter-logs-otlp-grpc";
import { OTLPLogExporter as HttpLogs } from "@opentelemetry/exporter-logs-otlp-proto";
import { OTLPMetricExporter as GrpcMetrics } from "@opentelemetry/exporter-metrics-otlp-grpc";
import { OTLPMetricExporter as HttpMetrics } from "@opentelemetry/exporter-metrics-otlp-proto";
import { OTLPTraceExporter as GrpcTraces } from "@opentelemetry/exporter-trace-otlp-grpc";
import { OTLPTraceExporter as HttpTraces } from "@opentelemetry/exporter-trace-otlp-proto";
import { BatchLogRecordProcessor } from "@opentelemetry/sdk-logs";
import { PeriodicExportingMetricReader } from "@opentelemetry/sdk-metrics";
import { NodeSDK } from "@opentelemetry/sdk-node";

const grpc = process.env.OTEL_EXPORTER_OTLP_PROTOCOL === "grpc";
process.env.OTEL_EXPORTER_OTLP_ENDPOINT ||= grpc ? "http://127.0.0.1:4317" : "http://127.0.0.1:7070";

const sdk = new NodeSDK({
  traceExporter: grpc ? new GrpcTraces() : new HttpTraces(),
  // Cumulative temporality (the SDK default) is what tiny-eye stores; export every 10 s (default is 60 s).
  metricReaders: [
    new PeriodicExportingMetricReader({ exporter: grpc ? new GrpcMetrics() : new HttpMetrics(), exportIntervalMillis: 10_000 }),
  ],
  logRecordProcessors: [new BatchLogRecordProcessor({ exporter: grpc ? new GrpcLogs() : new HttpLogs() })],
});
sdk.start();
console.log(`${process.env.OTEL_SERVICE_NAME}: OTLP ${grpc ? "gRPC" : "HTTP"} → ${process.env.OTEL_EXPORTER_OTLP_ENDPOINT}`);

for (const sig of ["SIGINT", "SIGTERM"] as const) {
  process.on(sig, () => sdk.shutdown().finally(() => process.exit(0)));
}
