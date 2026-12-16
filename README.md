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

> **Beta (v0.1.0-beta.2).** A node works end to end and is tested against Prometheus; several
> nodes can share one bucket as a fleet. APIs, the config and the storage layout may still change
> before 1.0.0. See [Status](#status).

| | |
| :--- | :--- |
| **One binary** | Ingest, storage, queries, a web UI and an MCP server for AI agents. |
| **One folder, in git** | Config and dashboards in `~/.tiny-eye`, a git repository: every save is a commit. |
| **Open storage** | Sorted Parquet on disk or S3, cataloged by DuckLake. DuckDB, Spark or pandas read it as is. |
| **Prometheus-exact** | Queries are checked point by point against Prometheus: [105/105 cases](docs/deep-dive/evidence/tqs-coverage.md). |
| **AI-native** | Claude and ChatGPT query it and draw the answers as charts in the chat. |

## Quick start

```bash
curl -fsSL https://raw.githubusercontent.com/tinnguyenhuuletrong/tiny-eye/main/install.sh | sh
~/.tiny-eye/tiny-eye            # web UI at http://127.0.0.1:7070
```

Prebuilt for Linux (x86_64, arm64) and macOS (Apple silicon), with the web UI inside; update
later with `~/.tiny-eye/tiny-eye update`. The first start writes the config,
`~/.tiny-eye/tiny-eye.yaml`, and keeps the dashboards and data beside it, all in one git
repository ([the config folder](docs/getting-started/installation.mdx#the-config-folder)). Or use the container image, with the config folder in the `tiny-eye-data` volume:

```bash
docker run -p 127.0.0.1:7070:7070 -p 127.0.0.1:4317:4317 -v tiny-eye-data:/data ghcr.io/tinnguyenhuuletrong/tiny-eye
```

The UI starts empty. Next:

| I want to… | Do this |
| :--- | :--- |
| see it with data in 5 minutes | the [quickstart](docs/getting-started/quickstart.md): send a metric, a trace and a log with `curl`, then query them |
| see a real app | the [demo shop](docs/examples/demo-shop.md) from a clone: `make demo`, `make demo-app`, `make demo-load` (needs Bun; Docker for the load) |
| send my app's telemetry | point any OpenTelemetry SDK at it: `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:7070 OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf`, or gRPC on `:4317` ([more](docs/examples/sending-data.md)) |
| ask an AI about it | see [Ask an AI](#ask-an-ai) below |

## Ask an AI

tiny-eye is an MCP server. Claude and ChatGPT find your metrics, write the queries, and draw the
answers in the chat: charts, tables, trace waterfalls, whole dashboards.

<img src="docs/assets/claude-connector.gif" alt="Claude.ai with the tiny-eye connector: it shows the shop dashboard, charts requests by route, finds the slowest failed checkout and draws its trace waterfall, then lists error logs" width="100%">

| Where | Setup | You get |
| :--- | :--- | :--- |
| Claude Code, on this machine | `claude mcp add --transport http tiny-eye http://127.0.0.1:7070/mcp` | text answers |
| Claude.ai, ChatGPT | an HTTPS tunnel and a password, about 5 minutes ([guide](docs/examples/ai-agents-mcp.md#claude-and-chatgpt-connectors)) | charts, as above |

Then ask "which route has the worst p99 right now, and why?".

**Let an assistant run your machine.** In [`examples/machine`](examples/machine), an assistant
([tiny-assistant](https://github.com/tinnguyenhuuletrong/tiny-assistant) or Claude Code) starts a
metrics agent for this computer, builds its dashboard in tiny-eye, then finds and stops a runaway
process ([guide](docs/examples/assistant-machine.md)). tiny-assistant shows tiny-eye's charts in the
chat, with a working time range:

<img src="docs/assets/assistant-machine.gif" alt="tiny-assistant on the left builds a dashboard and shows it live in the chat, tiny-eye on the right shows the same data; then the assistant finds and stops runaway processes" width="100%">

## How it works

<img src="docs/assets/how-it-works.gif" alt="Animated diagram: writes are acknowledged after the WAL fsync and queryable from the in-memory hot tail; each flush writes one sorted Parquet file per table and hour; a commit envelope is checkpointed into DuckLake; a TQS query is compiled to SQL that DuckDB runs over the lake plus the hot tail" width="100%">

A write is queryable as soon as it is acknowledged. Flushes turn it into sorted Parquet,
compaction and retention run in the same process, and queries read the lake plus the newest rows
in memory. Dashboards are YAML in git, and every save from the UI is a commit; a panel marked `materialize: true` keeps its computed
points, so a 6 h panel refreshes in about 37 ms instead of 443 ms
([how](docs/deep-dive/materialized-panels.md)). Several nodes can share one bucket and query each
other's data, with no coordinator ([fleet](docs/examples/run-a-fleet.md)).

More: [Architecture](docs/deep-dive/architecture.md).

## Documentation

The full docs are at **[tinnguyenhuuletrong.github.io/tiny-eye](https://tinnguyenhuuletrong.github.io/tiny-eye/)**
(sources in [`docs/`](docs)).

| | |
| --- | --- |
| Get started | [Quickstart](docs/getting-started/quickstart.md) · [Install and configure](docs/getting-started/installation.mdx) · [Concepts](docs/getting-started/concepts.md) |
| Guides | [Demo shop](docs/examples/demo-shop.md) · [Sending data](docs/examples/sending-data.md) · [Query cookbook](docs/examples/query-cookbook.md) · [Dashboards as code](docs/examples/dashboards-as-code.md) · [AI agents (MCP)](docs/examples/ai-agents-mcp.md) · [Run a fleet](docs/examples/run-a-fleet.md) |
| How it works | [Architecture](docs/deep-dive/architecture.md) · [Write path](docs/deep-dive/write-path.md) · [Storage format](docs/deep-dive/storage-format.md) · [Query engine](docs/deep-dive/query-engine.md) · [Materialized panels](docs/deep-dive/materialized-panels.md) · [TQS reference](docs/deep-dive/tqs-reference.md) · [Configuration](docs/deep-dive/configuration.md) · [Operations](docs/deep-dive/operations.md) · [Security](docs/deep-dive/security.md) |
| Reference | [HTTP API](docs/reference/http-api.md) · [MCP tools](docs/reference/mcp-tools.md) · [Editor grammars](docs/reference/editor-grammars.md) |

## Status

**Works today:** Prometheus remote-write 1.0, OTLP metrics, traces and logs over HTTP
(protobuf and JSON) and gRPC, Loki JSON push; WAL durability with replay; flush, checkpoint, compaction and
retention; TQS 3 with Prometheus staleness semantics; YAML dashboards with save from the UI and
materialized panels; config and dashboards in one git folder, every change a commit; the web UI; MCP over HTTP and stdio, with OAuth sign-in for Claude and
ChatGPT connectors and charts in the chat (MCP Apps); bearer-token scopes; self-metrics; a fleet of nodes sharing
one bucket and querying each other's data; prebuilt binaries and a container image on every
release.

**Not built yet:** a settings page to edit the config from the web, separate buckets per region, Loki protobuf push, alerting, a
Grafana data source, native histograms, span events and links. Full list:
[Limitations and roadmap](docs/deep-dive/limitations-and-roadmap.md).

**By design:** in a fleet, another node's rows show up about 2 minutes after they are
acknowledged (each node is complete for its own data at once).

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
| Materialized panels answer exactly what raw queries answer, faster | `crates/engine/tests/materialize.rs` (12 query shapes, late data, restarts) and `make bench` | 6 h `sum by (rate)`: [every point equal](docs/deep-dive/evidence/bench-local.md#materialized-panels); one laptop run: 443 ms raw, 37 ms materialized |
| Trace lookups on S3 stay cheap | `make bench-s3` (MinIO) | absent trace id: [22 GETs before compaction, 2 after](docs/deep-dive/evidence/bench-s3.md) |
| Nodes sharing a bucket answer like one node holding everything | `crates/engine/tests/fleet.rs` (queries over two nodes vs one node, freshness, retention within the grace, stale and duplicate nodes) and `make fleet-poc` (3 nodes on MinIO with added latency, measured with the proof of concept's read-only viewer) | pass; [every query equal to the single node, catalog copy 43 KB gzipped](docs/deep-dive/evidence/fleet-poc.md) |

## Development

<details>
<summary>Build, test and the repository layout</summary>

From a clone, with Rust ([rustup](https://rustup.rs) installs the pinned version), a C/C++
compiler and Node.js 26 (LTS):

```bash
make run       # build the UI and the binary, serve 127.0.0.1:7070 with config/dev.yaml
make fmt lint test
make check     # everything CI runs
make help      # every target
```

The API (`api/openapi.yaml`), the stored tables (`schema/tables.yaml`) and the defaults
(`config/default.yaml`) are each defined once in YAML; the router, Arrow schemas, DDL, UI types,
MCP tools and editor grammars are generated from them. See [CONTRIBUTING.md](CONTRIBUTING.md).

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
