# Contributing to tiny-eye

Thanks for your interest. tiny-eye is a blob-first observability engine in one Rust binary;
this page covers the development setup, the daily loop and the rules that keep the codebase small.

## Development setup

You need:

- **Rust** via [rustup](https://rustup.rs). `rust-toolchain.toml` pins the exact version (with `rustfmt` and `clippy`), and `rustup install` (no arguments, run inside the repo) installs it. CI uses the same file; bump it on purpose, since a new version starts CI's Rust cache from scratch.
- **Node.js 26 (LTS)** for the web UI (`ui/`) and the documentation site (`website/`); `nvm use` picks it from `.nvmrc`.
- **[Bun](https://bun.sh) 1.x** for the examples (`examples/demo/app` and `examples/machine`, TypeScript). `make examples-lint` runs Biome (lint and format) and `tsc` on both; `bun run format` inside an example fixes style.
- **Docker** (optional): MinIO for `make bench-s3`, `make fleet-poc` and `make bench-all` (started by `make s3-up`), and k6 for the demo (`make demo-load`).

Then, once:

```bash
make tools   # pinned DuckDB extensions + Prometheus 3.16 (for the tests) into .tools/
make hooks   # optional: pre-commit hook running fmt + clippy (the same clippy as make lint)
```

`make help` lists every target.

## The loop

```bash
make fmt lint test   # format, clippy with -D warnings, unit + integration tests
make web-fmt         # format the web code (UI, website, examples) with Biome
make run             # single node on 127.0.0.1:7070 with config/dev.yaml
```

`make run` rebuilds only what changed: the web UI when a file in `ui/` or `api/openapi.yaml`
changed (`npm ci` only when `ui/package-lock.json` changed), and the binary when Rust code
changed. With nothing changed it starts in a few seconds. It fetches only the DuckDB extensions
(`make ext`); the test targets also fetch Prometheus (`make tools`).

Before opening a pull request, run everything CI runs:

```bash
make check
```

It runs the same steps as `.github/workflows/ci.yml`, in order: `ui` (build the web UI, needs
Node.js), `lint` (rustfmt check, clippy with `-D warnings`), `web-lint` (Biome on the UI, the
website and the examples, plus `tsc` on the examples; needs Node.js and Bun), `test` (unit and integration tests, including the
end-to-end comparison with Prometheus and the check that generated files are up to date),
`conformance` (TQS against Prometheus, point by point), and `docs` (builds the documentation
site, needs Node.js, fails on broken links).

## Principles

1. **Keep it simple.** The smallest design that meets the need. No layer, trait, crate or config
   knob without a second user. Three crates: `tqs`, `engine`, `server`; one binary.
   (`mcp-oauth` is a separate crate so other MCP servers can reuse it.)
2. **One source of truth, generated everywhere else.** Never hand-write what a definition already says:

   | Definition | Generates |
   | --- | --- |
   | `api/openapi.yaml` | axum router (operationId → `handlers::<id>`), response types, auth scopes, MCP tools, UI client types |
   | `schema/tables.yaml` | Arrow schemas, typed row builders, DuckLake and hot-tail DDL |
   | `config/default.yaml` | every default; user YAML and `TINY_EYE__*` env vars override |
   | `dashboards/*.yaml` | dashboards and panels (TQS documents in git) |

   Change the definition, rebuild; the compiler points at whatever must follow. Do not edit
   generated code (`target/**/out/*.rs`, `schema/generated/`, `docs/reference/mcp-tools.md`).
3. **Configuration-driven.** Behaviour (sizes, intervals, durability, retention, storage, auth)
   comes from config, not constants in code. A new knob gets its default in `config/default.yaml`.
4. **Proven, not claimed.** Every semantic rule has a test that can fail: TQS against Prometheus
   point by point (`make conformance`, with a mutation check), storage assumptions (`make poc`),
   the whole binary (`make e2e`), numbers (`make bench-all`, also run weekly on GitHub Actions). Results
   land in `docs/deep-dive/evidence/`.
5. **Code tells its own story.** Names, small functions and types say what the code does. Write
   a comment only for *why*, when the code cannot say it: a rule from outside, a trap, a
   trade-off. Before you write one, try a better name or a smaller function. No history, no
   issue numbers (they go in the commit message), no commented-out code (git keeps it).
   It holds for the Rust crates and the web code alike (`ui/src`, `examples`, `website/src`).
   `crates/server/tests/comments.rs` checks this in `make test`:

   | Rule | Limit |
   | --- | --- |
   | Comment lines in a row (`//`, `///`, `/* */`, `/** */`) | 3 (`//!` module docs: 6) |
   | Characters in one comment line | 100 |
   | Issue numbers (`#74`) and commented-out code | none |
   | Comment lines per crate and per web area | a budget that only goes down; lower it when you remove comments |
6. **Simple English.** Comments, docs, error messages and commit messages use short sentences
   and common words, so a reader who is not a native speaker understands them at once.

## Conventions

- Rust 2024, `cargo fmt` (max width 140), clippy with `-D warnings`, `unsafe` is forbidden.
- Web code (TypeScript, CSS, JSON): one Biome config for all of it, `biome.json` at the root
  (width 140, double quotes, recommended rules). `make web-lint` checks, `make web-fmt` fixes.
  Suppress a rule only on the line, with the reason: `// biome-ignore lint/...: why`.
- Every query string is a bound parameter; only validated identifiers and numbers are formatted into SQL.
- Errors: `anyhow` with context at boundaries; HTTP errors map to problem codes.

## Adding an API endpoint

1. Add the operation to `api/openapi.yaml`: path, `operationId`, `x-scope`
   (`public` | `ingest` | `query` | `admin`), request and response schemas, and `x-mcp-tool`
   if agents should be able to call it.
2. Build (`cargo build`). The generated router now references `handlers::<operationId>`,
   so the build fails until the handler exists.
3. Implement the handler in `crates/server/src/handlers.rs`, using the generated types, and add a test.
4. Run `make schemas` to regenerate `schema/generated/` and `docs/reference/mcp-tools.md`
   (a test fails if they are stale). Run `npm run gen` in `ui/` if the UI uses the endpoint.

## Commit messages

- Subject in the imperative mood, about 50 characters, no trailing period:
  `Add retention dry-run endpoint`, not `Added ...` or `Adds ...`.
- A blank line, then a body that explains **why** the change is needed and any trade-offs;
  the diff already shows what changed.
- One logical change per commit; keep `make check` green on each.

## Documentation

The docs live in [`docs/`](docs) as Markdown and are published with Docusaurus from
[`website/`](website) to GitHub Pages. Update them in the same pull request as the behaviour they
describe. Preview locally:

```bash
cd website
npm install
BASE_URL=/ npm start   # http://localhost:3000/, reloads on edits in docs/
```

`BASE_URL=/ npm run build` fails on broken links; run it before pushing doc changes.

## Reporting bugs and security issues

Open an issue with the bug report template. Report security vulnerabilities privately as
described in [SECURITY.md](SECURITY.md), not in a public issue.

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](LICENSE).
