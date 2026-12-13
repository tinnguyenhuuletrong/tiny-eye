# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0-beta.2] - 2026-12-13

Config and dashboards move into one folder, `~/.tiny-eye` by default, kept in git. Data from
0.1.0-beta.1 is not moved: a release install kept it in `data/` of the directory it started in,
the container at the root of `/data`; move it to `data/` in the config folder.

### Changed

- One config folder, in git. Without `--config` the node uses `~/.tiny-eye/tiny-eye.yaml`
  (`$TINY_EYE_HOME/tiny-eye.yaml` when set); the first start writes it (comments only), the
  example dashboards and `git init`. A file given with `--config` must exist. Every dashboard
  save (web, API, MCP) is a commit, and hand edits are committed at the next start. No git, or a
  folder inside another repository: no history, and the node says so.
- Relative paths in the config are relative to the config file, not to the working directory.
  The examples keep their data beside their config (`examples/demo/data`, `config/data`).
- The container sets `TINY_EYE_HOME=/data`: the `/data` volume is the config
  folder (dashboards included, git in the image). The path environment variables are gone, so
  a volume from 0.1.0-beta.1 keeps its old data at `/data/objects`, `/data/catalog.ducklake`
  and so on, where this version does not look: move them under `/data/data/`.
- A config file never holds a secret the node sends: the S3 keys and a `catalog.url` password
  come from `TINY_EYE__*` variables, and a file that sets one is refused at start.
- Release tarballs no longer carry `dashboards/`: the binary writes them on its first start.
- No config names the DuckDB extensions: the default finds them next to the binary (release,
  container) or, for a binary built in a clone, in `.tools/duckdb_ext`. The image keeps them
  next to the binary and drops `TINY_EYE__DUCKDB__EXTENSION_DIR`.
- The container's user has its own home (`/home/tinyeye`), so the `/data` volume gets git
  history.
- Node 26 (the current LTS) builds the web UI and the docs site, named once in `.nvmrc` (CI,
  releases and the image use it). Node 20's npm skipped a native module on arm64, so
  `make docker` failed there.

## [0.1.0-beta.1] - 2026-12-12

The first release, a beta: a node works end to end and is tested against Prometheus, but APIs,
the configuration and the storage layout may still change before 1.0.0
([limitations and roadmap](docs/deep-dive/limitations-and-roadmap.md)).

### Added

- `tiny-eye update [--to <tag>]`: a release install replaces itself with the newest release (a
  pre-release while there is no full one) or the given tag. It checks the tarball against
  `SHA256SUMS`, starts the new binary before swapping anything, and keeps data and dashboards;
  containers and source builds are told what to do instead.
- Claude.ai and ChatGPT connectors draw answers in the chat (MCP Apps): `run_tqs`,
  `get_trace_waterfall`, `search_logs` and `get_dashboard` results open one view compiled into the
  binary (`ui://tiny-eye/view.html`): charts, stats, tables, waterfalls, log lines and whole
  dashboards with a time picker. The view's rows travel in `_meta`, never as text the model reads.
- OAuth 2.1 sign-in for `/mcp`, as the reusable `mcp-oauth` crate: discovery metadata, client ID
  metadata documents (Claude's default) and dynamic registration, PKCE, rotating refresh tokens
  with reuse detection, revocation. Accounts come from `auth.oauth.accounts` with Argon2id hashes
  (`tiny-eye hash-password`); a configurable lockout (`auth.oauth.lockout_failures`,
  `auth.oauth.lockout`); a password change signs that account out.
- MCP over streamable HTTP at `/mcp` on the node, next to the stdio bridge: a TQS primer at
  `initialize`, dashboards as resources, and task tools (`get_trace_waterfall`, `search_logs`,
  `list_dashboards`, `get_dashboard`, admin-only `save_panel`). A token sees only the tools its
  scopes allow.
- OTLP over gRPC on `:4317` (metrics, traces, logs; same tokens as HTTP), on by default.
- Prebuilt releases: a `v*` tag builds `tiny-eye-<os>-<arch>.tar.gz` for Linux amd64 and arm64
  and macOS arm64 (binary with the web UI embedded, the pinned DuckDB extensions, dashboards) and
  attaches them with `SHA256SUMS` to a GitHub release, next to the container image. `install.sh`
  downloads the right one, checks it and installs it into `~/.tiny-eye`. `make dist` and
  `make dist-test` build and check the tarball locally.
- `duckdb.extension_dir` defaults to `{exe_dir}/duckdb_ext` (the directory of the running
  binary), so a release runs offline from any working directory; a directory that does not exist
  falls back to DuckDB's auto-install with a warning.
- Weekly benchmark on GitHub Actions (`.github/workflows/bench.yml`): runs `make bench-all` on a
  GitHub-hosted runner and commits the reports through a pull request it merges itself. Every
  report now opens with a run block (date, commit, machine, link to the run).
- `make fleet-poc`: proof of concept for independent nodes, each with its own catalog, read together
  from published catalog copies; report in `docs/deep-dive/evidence/fleet-poc.md`.
- Single-node engine in one Rust binary with three crates (`tqs`, `engine`, `server`).
- Ingest: Prometheus remote-write 1.0, OTLP/HTTP metrics, traces and logs (protobuf and JSON,
  gzip), Loki push (JSON); sample-age bounds, secret attribute redaction, arena limit with 429.
- Durability modes `wal` (group-committed fsync, replay on restart; the single-node default) and `memory`.
- Storage: flush per (table, hour) to sorted ZSTD Parquet with page statistics, delta and
  byte-stream-split encodings and a `trace_id` bloom filter; envelopes written with create-only PUT;
  local disk or S3.
- Checkpointer into a DuckLake catalog (idempotent via `applied_envelopes`), hot tail with a
  per-node watermark, hourly L0 → L1 compaction with `positive_delta`, series and duplicate-sample
  dedup, retention through DuckLake.
- TQS 3 query language compiled to DuckDB SQL, reproducing Prometheus semantics including staleness;
  O(series × steps) window evaluation via running sums and ASOF joins; formulas; catalog discovery.
- HTTP API generated from `api/openapi.yaml` (router, types, bearer-token scopes), validation with
  problem codes, self-metrics.
- MCP stdio bridge (`tiny-eye mcp`) with tools generated from the OpenAPI definition.
- YAML dashboards in git; a panel is a TQS query plus UI state, and `PUT` saves the UI state back
  to the YAML file.
- Web UI (Preact + Vite) embedded in the binary and served at `/`, with API types generated from
  `api/openapi.yaml`: dashboards (uPlot charts with a synced crosshair, stats with sparklines,
  tables, logs, traces; edit layout by drag and corner-resize on a 12-column grid; add panel; save
  to the YAML file), Explore (pill builder and a TQS editor validated live by the engine, synced
  both ways), trace search with waterfalls, log search with patterns and volume by level.
- Catalog discovery reports metric types and a sample of label values per label.
- `tiny-eye config` prints the effective configuration as YAML that loads back as a config file.
- Generated JSON Schemas for TQS, dashboards and config, a formula grammar and MCP tool docs
  (`make schemas`, kept in sync by a test).
- Evidence: TQS conformance against Prometheus 3.16 point by point with a mutation check
  (`make conformance`), end-to-end comparison of the whole binary against Prometheus (`make e2e`),
  storage proof of concept (`make poc`), benchmarks on local disk and MinIO (`make bench`, `make bench-s3`).
- Examples on Bun and TypeScript. Demo: a shop instrumented with OpenTelemetry (manual spans, metrics and trace propagation, Biome lint and format, `make examples-lint`), k6 load, a dashboard, ad-hoc queries and
  MCP setup for Claude Code / Claude Desktop (`make demo`, `make demo-app`, `make demo-load`).
- Container image: multi-stage `Dockerfile` (web UI, binary, pinned DuckDB extensions; non-root,
  data in a `/data` volume), `make docker`, and a release workflow publishing multi-arch images to
  GitHub Container Registry on version tags.
- Documentation site (Docusaurus, `website/`) published to GitHub Pages, and standard project files
  (license, contributing guide, security policy, code of conduct, issue and PR templates, Dependabot).
- Docs site landing page, local search, hand-written sidebar, install tabs, Geist theme.
- Animated "How it works" diagram and a getting-started video, recorded from HTML sources with
  headless Chrome and ffmpeg (`make media`, sources in `docs/assets/media/`).
- The binary prints a start banner with the UI URL, the ingest endpoints and the MCP command.
- `examples/machine`: a dependency-free machine agent (CPU, memory, load, network, disk, busiest
  processes over OTLP) and a project folder (`CLAUDE.md`, `.mcp.json`) that lets an assistant such
  as tiny-assistant or Claude Code start collecting, build a dashboard and act on the machine;
  `make machine`, `make machine-agent`, `make machine-hog`; a recorded demo video.
- "What makes it different" docs page and landing section; materialized panels documented as
  designed, not built.
- Materialized panels memory bounds: `materialize.max_panels`, `max_points_per_panel` (oldest steps are
  dropped; a panel too wide for 240 steps is not stored) and `max_slice_points` (the background slice
  shrinks for wide panels); gauges `tiny_eye_materialized_{stored_points,panels,tick_milliseconds}` and
  `..._trimmed_points_total`; the benchmark reports RSS over 240 more ticks.
- Materialized panels explainer: a worked example with ASCII drawings at the top of the docs page, and an
  animation (`docs/assets/materialized-panels.{gif,mp4,png}`, `make media`) on the landing page, README and
  "Why tiny-eye".
- Materialized dashboard panels, phase 1 of spec section 9.1: `materialize: true` on a panel
  keeps its computed points in a node-local DuckDB file (`materialize.path`, `resolution`,
  `settle`), extends them in a background task, recomputes stored steps when late samples
  arrive, and answers reads from stored points plus computed head, tail and the point at `to`,
  equal to the raw query at the same timestamps. No backfill. Responses carry `materialized`;
  `make bench` measures reads, range, coverage, ad-hoc queries, background cost and storage;
  the UI marks such panels "stored" and offers "Store points" when adding a panel.
- The default step is the smallest round step giving at most ~300 points (1h → 15s, 6h → 2m,
  12h → 3m, 24h → 5m, 7d → 1h).
- OTLP data points with the `NoRecordedValue` flag are stored as staleness markers, so a series
  that ends (a process exits) stops instead of repeating its last value for 5 minutes.
- Fleet: nodes that share `storage.url` find each other there and answer queries over all their
  data. Each node publishes a gzipped copy of its catalog (`fleet.publish_interval`) with a manifest
  `_fleet/<node.id>.json`, and attaches the other nodes' copies read-only (`fleet.refresh_interval`);
  a node alone answers as before. Another node's rows show up to about 2 minutes after they are
  acknowledged. Self-metrics `tiny_eye_fleet_nodes`, `tiny_eye_fleet_oldest_copy_age_seconds`,
  `tiny_eye_fleet_publishes_total` and `tiny_eye_fleet_errors_total` (failed publishes, failed
  refreshes and rejected manifests and copies). When two processes use the same `node.id`, the
  newest wins and the older stops publishing until the newer one's manifest has not been written
  for `coordinator.snapshot_grace`. Other nodes' manifests and catalog copies are untrusted: a
  manifest larger than 64 KiB is not read, and a copy is rejected when its key or data files are
  outside the publisher's prefix, it is larger than `fleet.max_copy_bytes` (new, default 256MB)
  compressed or decompressed, it is not a gzipped DuckLake catalog, its metadata database holds
  anything but DuckLake's own tables, it defines views or macros, or its tables differ from this
  build's schema; a rejected copy is not downloaded again for the same snapshot. Manifests
  (format 2) carry the publisher's `snapshot_grace_ms`; readers use the smaller grace, take the
  earlier of the manifest's time and the bucket's as the publish time, and drop a copy that is too
  old even when a refresh fails. A refresh gives up what it has not done within
  `fleet.refresh_interval`, and a manifest that cannot be fetched keeps its node's fresh copy.
  Materialized panels recompute stored steps when rows from another node become visible late,
  counting only the files added since the copy they already include (kept in
  `materialize.path`), so restarts of a node with the same catalog recompute nothing old. A
  `postgres:` catalog is refused with non-zero fleet intervals; `_fleet` is not allowed as
  `node.id` or `node.region`.
  Guide: "Run a fleet" (`docs/examples/run-a-fleet.md`).

### Changed

- Breaking: every node writes its objects under `<node.region>/<node.id>/` of `storage.url`
  (`local/node-0/` by default) and envelopes as `commits/<epoch>-<seq>.json` there. Data written by
  earlier builds is not read and not migrated: the node refuses to start on a catalog written by
  an earlier build (or after `node.region`/`node.id` changed) and says so. Start with an empty data
  directory, and keep the old build to read the old data. `node.id` and `node.region` must be
  letters, digits, `.`, `_` or `-`; an empty value falls back to the default.
- `freshness_s` in query responses is the age of the oldest other-node catalog copy the query read
  (still 0 on a node alone; it was always 0).
- Retention expires a catalog snapshot once a newer one has existed for `coordinator.snapshot_grace`
  (default 10m, was a fixed 10 minutes after the snapshot was created), validated to cover
  `fleet.publish_interval + 3 × fleet.refresh_interval + query.timeout`. `0s` is accepted only for
  the two fleet intervals.
- `--role` other than `all` says that only `--role all` exists and that several nodes run as a
  fleet.
- First-run experience:
  - `tiny-eye --help` (`-h`, `help`) prints the usage and `--version` (`-V`) the version. An
    unknown flag such as `--confg` or an unknown command fails with a pointer to `--help` instead
    of starting a node with the defaults.
  - `make run`, `make demo` and `make machine` rebuild only what changed: the web UI only when
    `ui/`, its lockfile or `api/openapi.yaml` changed, `npm ci` only when the lockfile changed. A
    restart with nothing changed no longer recompiles the server. They fetch only the DuckDB
    extensions (new `make ext`); the test targets still fetch Prometheus too (`make tools`). The
    extensions are downloaded over HTTPS (Makefile and Dockerfile).
  - A malformed TQS document reports the JSON path of the bad value (`queries[0].fn.op`) instead
    of `$`. A query body that is not JSON says what a body should be.
  - A second node on the same machine stops before it touches the first one's files: the port is
    bound first, a held catalog or materialized-panels file names its holder and what the second
    node needs of its own, and a held materialized-panels file is no longer moved aside (that
    broke the running node). `tiny-eye mcp` says when the node is not running (`cannot reach
    tiny-eye at ...`).
  - The effective configuration is logged at `debug` instead of `info` (`tiny-eye config` prints
    it). The ready banner shows this binary's absolute path in the MCP command and a query file
    that exists (`api/examples/error-logs.json`). Shutdown ends with a `stopped:` line.
  - A fleet node logs `fleet: attached <node> ...` when another node's data becomes visible and
    `fleet: dropped <node> (<reason>)` when it stops, once each.
  - `make help` lists targets with digits in their names (`e2e`, `s3-up`, `bench-s3`). `make check`
    runs the same steps as CI, `docs` included. The pre-commit hook runs clippy with the same
    features as `make lint`, so the two share one build cache.
  - Docs: the deep-dive section is called "How it works" (it collided with "Core concepts"),
    `/docs/` opens the introduction, list rows returning strings is documented, and
    `config/default.yaml` comments use plain words and doc links instead of spec references.

### Fixed

- Flush retry order, connection pool leak on abandoned queries, auth and validation issues found in review.
- `exists` conditions bound the attribute key twice and failed.
- Dashboard vars are applied to spans/logs conditions of list kinds; `search.order` and whole-trace
  condition operators are validated; spans/logs problem paths name `spans[j]` / `logs[j]`.
- Saving a dashboard keeps the file's leading comments; `run-panel.sh` applies dashboard vars.
- Retention keeps series rows a day longer than points; waiting for a query connection counts
  against the query timeout.
- UI: adding a panel while editing the layout keeps the layout edits; the Add panel drawer works
  when opened before the catalog loads; resize drags read the current layout; stale validation
  responses in Explore are ignored.
- Demo shop exports metrics every 10 s (it fell back to the SDK's 60 s default).


[Unreleased]: https://github.com/tinnguyenhuuletrong/tiny-eye/compare/v0.1.0-beta.2...HEAD
[0.1.0-beta.2]: https://github.com/tinnguyenhuuletrong/tiny-eye/compare/v0.1.0-beta.1...v0.1.0-beta.2
[0.1.0-beta.1]: https://github.com/tinnguyenhuuletrong/tiny-eye/releases/tag/v0.1.0-beta.1
