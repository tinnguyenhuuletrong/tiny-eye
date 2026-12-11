# tiny-eye

**Metrics, logs and traces in one Rust binary, stored as Parquet you own.**
Send OpenTelemetry, Prometheus remote-write or Loki data; tiny-eye writes it as sorted Parquet to
disk or S3 and answers queries that return the same points as Prometheus.

[![CI](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/workflows/ci.yml/badge.svg)](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/workflows/ci.yml)
[![Docs](https://img.shields.io/badge/docs-tinnguyenhuuletrong.github.io%2Ftiny--eye-14b8a6)](https://tinnguyenhuuletrong.github.io/tiny-eye/)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Conformance](https://img.shields.io/badge/Prometheus%20conformance-105%2F105-3ccf91)](docs/deep-dive/evidence/tqs-coverage.md)

<a href="https://tinnguyenhuuletrong.github.io/tiny-eye/docs/getting-started/quickstart">
  <img src="docs/assets/getting-started.gif" alt="Starting tiny-eye and the demo shop, then the web UI: a live dashboard, layout editing, Explore, a trace waterfall and log patterns" width="100%">
</a>

> **Pre-release.** A node works end to end and is tested against Prometheus; several nodes can
> share one bucket as a fleet. APIs and the storage layout may still change. See [Status](#status).

## How it works

<img src="docs/assets/how-it-works.gif" alt="Animated diagram: writes are acknowledged after the WAL fsync and queryable from the in-memory hot tail; each flush writes one sorted Parquet file per table and hour; a commit envelope is checkpointed into DuckLake; a TQS query is compiled to SQL that DuckDB runs over the lake plus the hot tail" width="100%">

1. **Write.** A write is acknowledged once it is in the write-ahead log and the in-memory hot
   tail. So it is queryable at once.
2. **Flush.** Every flush interval, each table's rows become sorted Parquet files in object
   storage.
3. **Commit.** A create-only commit envelope adds those files to the DuckLake catalog in one
   snapshot.
4. **Query.** Queries run on embedded DuckDB over the lake plus the hot tail.
5. **Maintain.** Compaction and retention run hourly in the same process.

Details: [Architecture](docs/deep-dive/architecture.md).

### Materialized panels

<img src="docs/assets/materialized-panels.gif" alt="Animated explainer: without materialize every refresh scans 6 h of raw samples; with it a background task stores each finished step once, a refresh reads the stored points and computes only the newest steps, and a late sample is recomputed" width="100%">

Mark a dashboard panel `materialize: true` and tiny-eye keeps the points it has already
computed. A refresh reads the stored points and computes only the newest steps:

```
a 6 h sum by (rate) panel, one refresh:

without materialize   [raw][raw][raw] ... [raw][raw]   read + compute all 6 h                   443 ms
with materialize      [ # ][ # ][ # ] ... [ # ][ ? ]   stored points + compute only the newest  37 ms

  every 15 s a background task stores one more finished step
  a late sample: delete the stored steps from its timestamp on, compute them again
```

The answer is the same as the raw query's. Details:
[Materialized panels](docs/deep-dive/materialized-panels.md#the-idea-in-60-seconds).

## What you get

- **One binary.** Ingest, storage, query engine, web UI and an MCP server for AI agents, in one
  process with one YAML config.
- **Open storage.** Sorted, ZSTD-compressed Parquet on local disk or any S3 store with conditional
  writes, cataloged by DuckLake. Any DuckDB, Spark or pandas can read it.
- **Prometheus-exact queries.** TQS is a JSON query language compiled to DuckDB SQL and checked
  point by point against Prometheus 3.16: 105/105 conformance cases.
- **All three signals.** Rates, quantiles and formulas over metrics; trace search and waterfalls;
  log search and log patterns.
- **Dashboards as code.** YAML files in git, editable in the UI (drag, resize, add a panel), saved
  back to the same file. Mark a panel `materialize: true` and tiny-eye keeps its points up to date
  incrementally (spec section 9.1): the same answer, 10–12× faster on long-range
  aggregations once the range is stored (2–4× for quantiles and gauges, none for a single series).
  See [Materialized panels](#materialized-panels) above.
- **A fleet without a coordinator.** Point several nodes (one per region, or one on your laptop)
  at the same bucket. Each publishes a small copy of its catalog there and queries the others'
  copies, so any node answers over all their data, with other nodes' rows up to about 2 minutes
  behind. A node alone needs no setup.
  See [Run a fleet](docs/examples/run-a-fleet.md).

## Quick start

Install the latest release and start a node. Prebuilt for Linux (x86_64, arm64) and macOS on
Apple silicon, with the web UI and the DuckDB extensions bundled: no Rust, no Node.js, no
downloads at start.

```bash
curl -fsSL https://raw.githubusercontent.com/tinnguyenhuuletrong/tiny-eye/main/install.sh | sh
cd ~/.tiny-eye && ./tiny-eye     # web UI at http://127.0.0.1:7070, data in ~/.tiny-eye/data
```

Or run the container image (amd64 and arm64):

```bash
docker run -p 7070:7070 -p 4317:4317 -v tiny-eye-data:/data ghcr.io/tinnguyenhuuletrong/tiny-eye
```

The [quickstart](docs/getting-started/quickstart.md) sends a metric, a trace and a log line and
queries them; [Installation](docs/getting-started/installation.mdx) has the options.

**Try the demo shop.** From a clone, with Rust through [rustup](https://rustup.rs) (the repository pins the version; `rustup install` installs it), a C/C++ compiler, Node.js 20+ (web UI), Bun 1.x (the examples) and Docker (only for `make demo-load` and the S3 benchmarks):

```bash
git clone https://github.com/tinnguyenhuuletrong/tiny-eye && cd tiny-eye
make demo        # terminal 1: build and start tiny-eye on http://127.0.0.1:7070
make demo-app    # terminal 2: a Bun + TypeScript shop instrumented with OpenTelemetry
make demo-load   # terminal 3: k6 traffic for 3 minutes
```

Open **http://127.0.0.1:7070**. The first build compiles DuckDB and takes a few minutes; later
starts take a second. The [demo shop guide](docs/examples/demo-shop.md) walks through what to
look at.

**Send your own telemetry.** Any OpenTelemetry SDK or Collector:

```bash
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:7070
export OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
```

Prometheus and Grafana Alloy remote-write to `http://127.0.0.1:7070/api/v1/write`; Loki clients
push JSON to `/loki/api/v1/push`. More in [Sending data](docs/examples/sending-data.md).

**Query over HTTP.** A query is a JSON document:

```bash
curl -s localhost:7070/api/v1/query -d '{
  "tqs": "3", "id": "rps", "kind": "timeseries", "time": {"from": "-15m", "step": "30s"},
  "queries": [{"name": "r", "metric": "http_server_request_duration_count",
               "fn": {"op": "rate", "window": "1m"}, "agg": {"op": "sum", "by": ["http_route"]}}]}'
```

`POST /api/v1/validate` returns every problem with its JSON path. The
[query cookbook](docs/examples/query-cookbook.md) has recipes for every kind of query.

**Connect an AI agent.** The node is also an MCP server, at `/mcp`:

```bash
claude mcp add --transport http tiny-eye http://127.0.0.1:7070/mcp
```

Then ask "which route has the worst p99 right now, and why?". Behind HTTPS, Claude and ChatGPT
connectors sign in with OAuth against accounts in your config, and draw the answers as charts,
tables and trace waterfalls in the chat (MCP Apps). Setup for every client:
[AI agents over MCP](docs/examples/ai-agents-mcp.md).

**Let an assistant run your machine.** In [`examples/machine`](examples/machine), an assistant
([tiny-assistant](https://github.com/tinnguyenhuuletrong/tiny-assistant) or Claude Code) starts a
metrics agent for this computer, builds its dashboard in tiny-eye, then finds and stops a runaway
process ([guide](docs/examples/assistant-machine.md)):

<img src="docs/assets/assistant-machine.gif" alt="tiny-assistant on the left builds a dashboard in tiny-eye on the right, then finds and stops runaway processes" width="100%">


## Documentation

The full docs are at **[tinnguyenhuuletrong.github.io/tiny-eye](https://tinnguyenhuuletrong.github.io/tiny-eye/)**
(sources in [`docs/`](docs)).

| | |
| --- | --- |
| Get started | [Quickstart](docs/getting-started/quickstart.md) · [Installation](docs/getting-started/installation.mdx) · [Concepts](docs/getting-started/concepts.md) |
| Guides | [Demo shop](docs/examples/demo-shop.md) · [Sending data](docs/examples/sending-data.md) · [Query cookbook](docs/examples/query-cookbook.md) · [Dashboards as code](docs/examples/dashboards-as-code.md) · [AI agents (MCP)](docs/examples/ai-agents-mcp.md) · [Run a fleet](docs/examples/run-a-fleet.md) |
| How it works | [Architecture](docs/deep-dive/architecture.md) · [Write path](docs/deep-dive/write-path.md) · [Storage format](docs/deep-dive/storage-format.md) · [Query engine](docs/deep-dive/query-engine.md) · [Materialized panels](docs/deep-dive/materialized-panels.md) · [TQS reference](docs/deep-dive/tqs-reference.md) · [Configuration](docs/deep-dive/configuration.md) · [Operations](docs/deep-dive/operations.md) · [Security](docs/deep-dive/security.md) |
| Reference | [HTTP API](docs/reference/http-api.md) · [MCP tools](docs/reference/mcp-tools.md) · [Editor grammars](docs/reference/editor-grammars.md) |

## Status

**Works today:** Prometheus remote-write 1.0, OTLP metrics, traces and logs over HTTP
(protobuf and JSON) and gRPC, Loki JSON push; WAL durability with replay; flush, checkpoint, compaction and
retention; TQS 3 with Prometheus staleness semantics; YAML dashboards with save from the UI and
materialized panels; the web UI; MCP over HTTP and stdio, with OAuth sign-in for Claude and
ChatGPT connectors and charts in the chat (MCP Apps); bearer-token scopes; self-metrics; a fleet of nodes sharing
one bucket and querying each other's data; prebuilt binaries and a container image on every
release.

**Not built yet:** separate buckets per region, Loki protobuf push, alerting, a
Grafana data source, native histograms, span events and links. Full list:
[Limitations and roadmap](docs/deep-dive/limitations-and-roadmap.md).

**Replaced by the fleet:** the spec's cluster roles (separate ingest/query nodes, leased
coordinator, hot-tail RPC); another node's rows show up to about 2 minutes after they are
acknowledged.

## Evidence

Every claim comes from a test that can fail; reports are generated into
[`docs/deep-dive/evidence/`](docs/deep-dive/evidence). The benchmarks run every Monday on a
GitHub-hosted runner ([`bench` workflow](.github/workflows/bench.yml)), which commits fresh
reports; each new report opens with a run block (date, commit, machine, link to the run).

| Claim | How | Result |
| --- | --- | --- |
| TQS returns what Prometheus returns | `make conformance`: 34 metric cases, real panel shapes, spans, logs, traces, validation and injection cases, a mutation check | [105/105 cases, 16/16 mutants caught](docs/deep-dive/evidence/tqs-coverage.md) |
| The whole binary returns what Prometheus returns | `make e2e`: the same remote-written samples in Prometheus 3.16 and tiny-eye, spread over Parquet, a pending envelope and RAM | [20/20 panels equal](docs/deep-dive/evidence/e2e.md) |
| Acknowledged data survives a crash | `crates/engine/tests/node.rs`: crash without flush, WAL replay, retried flushes, no double counting | pass |
| Ingest and query speed (2,620 series × 6 h) | `make bench`, weekly on GitHub Actions | [latest report](docs/deep-dive/evidence/bench-local.md); one 8-core laptop run: about 1.6 M samples/s remote-write, 6 h `sum by (rate)` about 0.6 s, histogram p99 about 70 ms, trace by id 11 ms |
| Materialized panels answer exactly what raw queries answer, faster | `crates/engine/tests/materialize.rs` (12 query shapes, late data, restarts) and `make bench` | 6 h `sum by (rate)`: [every point equal](docs/deep-dive/evidence/bench-local.md#materialized-panels); one laptop run: 443 ms raw, 38 ms materialized |
| Trace lookups on S3 stay cheap | `make bench-s3` (MinIO) | absent trace id: [22 GETs before compaction, 2 after](docs/deep-dive/evidence/bench-s3.md) |
| Nodes sharing a bucket answer like one node holding everything | `crates/engine/tests/fleet.rs` (queries over two nodes vs one node, freshness, retention within the grace, stale and duplicate nodes) and `make fleet-poc` (3 nodes on MinIO with added latency, measured with the proof of concept's read-only viewer) | pass; [every query equal to the single node, catalog copy 43 KB gzipped](docs/deep-dive/evidence/fleet-poc.md) |

## Development

```bash
make tools     # once: pinned DuckDB extensions + Prometheus (for the tests) into .tools/
make run       # build the UI and the binary (only what changed), serve 127.0.0.1:7070 with config/dev.yaml
make dist      # the release tarball for this machine (what install.sh downloads); make dist-test starts it offline
make fmt lint test
make check     # everything CI runs: UI build, lint, examples lint, tests (incl. end-to-end), conformance, docs
make bench-all # every benchmark (needs Docker for MinIO); reports into docs/deep-dive/evidence/
make help      # every target
```

The API (`api/openapi.yaml`), the stored tables (`schema/tables.yaml`) and the defaults
(`config/default.yaml`) are each defined once in YAML; the router, Arrow schemas, DDL, UI types,
MCP tools and editor grammars are generated from them. See [CONTRIBUTING.md](CONTRIBUTING.md).

<details>
<summary>Repository layout</summary>

| Path | Contents |
| --- | --- |
| `api/` | `openapi.yaml`: the HTTP API, auth scopes and MCP tools are generated from it; TQS examples |
| `config/` | `default.yaml` (every default, embedded in the binary) and `dev.yaml` |
| `crates/tqs` | TQS model, validator, formula parser, SQL compiler, conformance suite |
| `crates/engine` | WAL, hot tail, flush, checkpoint, compaction, retention, queries, dashboards |
| `crates/server` | The binary: HTTP handlers, receivers, auth, MCP server, embedded UI, benchmark |
| `crates/mcp-oauth` | OAuth 2.1 for an MCP server on axum (discovery, registration, PKCE, rotating refresh tokens, Argon2id accounts); reusable |
| `dashboards/` | Dashboards as YAML |
| `deploy/` | Docker Compose for a local MinIO (the image itself is built by `Dockerfile`) |
| `docs/` | Documentation, generated evidence reports, and `assets/media/` (sources of the GIFs) |
| `examples/` | The demo shop: Bun + TypeScript app, k6 load, dashboard, queries |
| `research/` | The specification and the research it is based on |
| `schema/` | `tables.yaml` (stored tables) and `generated/` (JSON Schemas, MCP tools, grammar) |
| `ui/` | Web UI (Preact + Vite, embedded in the binary) and `prototype/` (the design prototype) |
| `website/` | Docusaurus site that publishes `docs/` |

</details>

## License

Apache-2.0. See [LICENSE](LICENSE).
