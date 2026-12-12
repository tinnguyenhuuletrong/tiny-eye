---
title: Quickstart
description: Run a node, send a metric, a trace and a log line with curl, and query them with TQS in about 5 minutes.
sidebar_position: 1
---

This page takes you from nothing to a running node with data you sent yourself. You need two
terminals and about 5 minutes.

```mermaid
flowchart LR
  A[1. Install] --> B[2. Run] --> C[3. Send data with curl] --> D[4. Query] --> E[5. Open the UI] --> F[6. Ask an AI]
```

Prefer a ready-made app with traffic? From a clone, `make demo`, `make demo-app` and
`make demo-load` run the [demo shop](../examples/demo-shop.md); this is what it looks like (this
page gives you three data points, the shop gives you this):

![Starting tiny-eye and the demo shop, then the web UI: a live dashboard, layout editing, Explore, a trace waterfall and log patterns](../assets/getting-started.gif)

## Prerequisites

- Linux (x86_64 or arm64) or macOS on Apple silicon for the prebuilt binary; anything that runs
  Docker for the container image. Other platforms [build from source](installation.mdx#build-from-source).
- **curl** and **jq** for the commands below.

## 1. Install

Install the latest release into `~/.tiny-eye` (the binary, with the web UI and the pinned DuckDB
extensions next to it; see [Installation](installation.mdx) for options):

```bash
curl -fsSL https://raw.githubusercontent.com/tinnguyenhuuletrong/tiny-eye/main/install.sh | sh
```

## 2. Run a node

In the first terminal:

```bash
~/.tiny-eye/tiny-eye
```

Or, with Docker instead of steps 1 and 2:

```bash
docker run -p 127.0.0.1:7070:7070 -p 127.0.0.1:4317:4317 -v tiny-eye-data:/data ghcr.io/tinnguyenhuuletrong/tiny-eye
```

The node listens on `127.0.0.1:7070`. Its first start writes a config, `~/.tiny-eye/tiny-eye.yaml`,
and keeps everything in that folder (in the container, the `tiny-eye-data` volume):

```text
~/.tiny-eye/
  tiny-eye.yaml   the config: only what differs from the defaults
  dashboards/     dashboards as YAML
  data/           your telemetry
```

The folder is a git repository: every change to the config or a dashboard is a commit. It starts in about a second.
Wait for the line `tiny-eye 0.1.0 is ready` (the version may differ), followed by the addresses
to use, then check it from the second terminal:

```bash
curl -s localhost:7070/healthz
# ok
```

:::tip[From a clone]
Working on tiny-eye itself? `make run` builds the web UI and the binary, then starts a node with
`config/dev.yaml` (faster flushes, data under `config/data` in the clone). It needs Rust, a C/C++
compiler and Node.js; see [Build from source](installation.mdx#build-from-source). The first
build compiles DuckDB and takes several minutes.
:::

## 3. Send data

tiny-eye refuses rows more than 1 hour old or 10 minutes in the future, so the examples stamp
everything with the current time. Run them in the second terminal, in the same shell session.

**A metric over OTLP/HTTP JSON.** A monotonic counter `http.server.requests` with three points,
30 seconds apart:

```bash
NOW=$(date +%s)
curl -s -X POST localhost:7070/v1/metrics -H 'Content-Type: application/json' --data-binary @- <<EOF
{"resourceMetrics":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"checkout"}}]},
  "scopeMetrics":[{"metrics":[{"name":"http.server.requests","sum":{"aggregationTemporality":2,"isMonotonic":true,
    "dataPoints":[
      {"timeUnixNano":"$((NOW-60))000000000","asDouble":10,"attributes":[{"key":"http.route","value":{"stringValue":"/cart"}}]},
      {"timeUnixNano":"$((NOW-30))000000000","asDouble":25,"attributes":[{"key":"http.route","value":{"stringValue":"/cart"}}]},
      {"timeUnixNano":"${NOW}000000000","asDouble":40,"attributes":[{"key":"http.route","value":{"stringValue":"/cart"}}]}]}}]}]}]}
EOF
```

tiny-eye stores it the way Prometheus would name it: `http_server_requests_total` with the labels
`job="checkout"` (from `service.name`) and `http_route="/cart"`.

**A trace over OTLP/HTTP JSON.** A failed `POST /cart` server span with one child span:

```bash
curl -s -X POST localhost:7070/v1/traces -H 'Content-Type: application/json' --data-binary @- <<EOF
{"resourceSpans":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"checkout"}}]},
  "scopeSpans":[{"spans":[
    {"traceId":"5b8efff798038103d269b633813fc60c","spanId":"eee19b7ec3c1b174","name":"POST /cart","kind":2,
     "startTimeUnixNano":"$((NOW-1))000000000","endTimeUnixNano":"${NOW}000000000",
     "status":{"code":2,"message":"payment timeout"}},
    {"traceId":"5b8efff798038103d269b633813fc60c","spanId":"0b1c2d3e4f5a6b7c","parentSpanId":"eee19b7ec3c1b174",
     "name":"charge card","kind":3,
     "startTimeUnixNano":"$((NOW-1))100000000","endTimeUnixNano":"$((NOW-1))900000000"}]}]}]}
EOF
```

**A log line over the Loki push API.** It carries the trace id as structured metadata:

```bash
curl -s -X POST localhost:7070/loki/api/v1/push -H 'Content-Type: application/json' --data-binary @- <<EOF
{"streams":[{"stream":{"service_name":"checkout","level":"error"},
  "values":[["${NOW}000000000","payment timeout after 2.5s",{"trace_id":"5b8efff798038103d269b633813fc60c"}]]}]}
EOF
```

Each request returns an empty success (`200` for OTLP, `204` for Loki). The rows are queryable
immediately. Check the engine's counters:

```bash
curl -s localhost:7070/metrics | grep -E 'ingested_rows_total|rejected_rows_total'
```

You should see 3 rows in `metrics_points`, 2 in `spans`, 1 in `logs`, and 0 rejected.

## 4. Query with TQS

TQS documents are JSON. Start by asking what exists:

```bash
curl -s localhost:7070/api/v1/catalog | jq
```

**Request rate per route**, one point every 15 seconds over the last 5 minutes. This is PromQL
`sum by (http_route) (rate(http_server_requests_total[2m]))`:

```bash
curl -s localhost:7070/api/v1/query -d '{"tqs":"3","id":"cart-rps","kind":"timeseries",
  "time":{"from":"-5m","step":"15s"},
  "queries":[{"name":"r","metric":"http_server_requests_total",
    "fn":{"op":"rate","window":"2m"},"agg":{"op":"sum","by":["http_route"]}}]}' \
  | jq '.series[] | {key, last: .points[-1]}'
```

Each point is `[epoch_ms, value]`.

**Failed traces**, slowest first:

```bash
curl -s localhost:7070/api/v1/query -d '{"tqs":"3","id":"errors","kind":"trace_search",
  "time":{"from":"-15m"},
  "search":{"trace":[{"field":"has_error","op":"=","value":true}],"order":"duration_desc"},
  "limit":10}' | jq '.rows'
```

**The trace as a waterfall:**

```bash
curl -s localhost:7070/api/v1/query -d '{"tqs":"3","id":"w","kind":"trace",
  "trace_id":"5b8efff798038103d269b633813fc60c","time":{"from":"-15m"}}' \
  | jq -r '.rows[] | "\("  " * (.depth|tonumber))\(.service_name) \(.span_name) \(.duration_ms)ms status=\(.status_code)"'
```

```text
checkout POST /cart 1000.000ms status=2
  checkout charge card 800.000ms status=0
```

List kinds return every value in `rows` as a string, numbers included (`"depth": "1"`). That is
why the command converts `depth` with `tonumber` before using it as a number.

:::tip
The example uses a fixed trace id. If you send the trace a second time, change `traceId` in both
spans, or the trace holds both copies and the waterfall shows its spans more than once.
:::

**Log lines that mention a timeout:**

```bash
curl -s localhost:7070/api/v1/query -d '{"tqs":"3","id":"logs","kind":"log_search",
  "time":{"from":"-15m"},
  "search":{"logs":[{"field":"body","op":"contains","value":"timeout"}],"order":"desc"},
  "limit":20}' | jq '.rows'
```

A mistake in a document returns `400` with every problem, its code and its JSON path, for
example `queries[0].fn.op` for an unknown function. A body that is not JSON returns one problem
at `$` with the line and column of the parse error. To check a document without running it,
send it to `/api/v1/validate` instead.

## 5. Open the web UI

Open [http://127.0.0.1:7070](http://127.0.0.1:7070) in a browser:

| Page | Try |
| :--- | :--- |
| Explore | pick `http_server_requests_total`, function `rate`: the chart of the counter you sent |
| Traces | the failed `POST /cart` trace, then its waterfall |
| Logs | the `payment timeout` line, with a link to its trace |


## 6. Ask an AI

The node is also an MCP server. Register it with Claude Code:

```bash
claude mcp add --transport http tiny-eye http://127.0.0.1:7070/mcp
```

Then ask: "Which traces failed in the last 15 minutes, and what do their logs say?" Claude.ai,
ChatGPT (with charts in the chat) and other clients: [AI agents over MCP](../examples/ai-agents-mcp.md).

## 7. Stop

Press Ctrl-C in the first terminal (`docker stop` for the container). tiny-eye flushes buffered
rows to Parquet and checkpoints them into the catalog before it exits. Your data stays in
`~/.tiny-eye/data` for the next start.

## Next steps

- [Concepts](concepts.md): signals, TQS documents, panels, and how fresh data is.
- [Demo shop](../examples/demo-shop.md): a real Bun and TypeScript app with load, a dashboard and an agent.
- [Sending data](../examples/sending-data.md): point OpenTelemetry SDKs, the Collector,
  Prometheus or Alloy at tiny-eye.
- [Query cookbook](../examples/query-cookbook.md): TQS recipes with their PromQL equivalents.
- [Dashboards as code](../examples/dashboards-as-code.md): dashboards are YAML files; the API serves them at `/api/v1/dashboards`.
