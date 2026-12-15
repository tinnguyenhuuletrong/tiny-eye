---
title: Security
description: Bearer tokens and scopes, OAuth sign-in for MCP connectors, injection safety, request and query limits, ingest redaction, MCP prompt-injection handling, and what is not built yet.
sidebar_position: 11
---

This page describes the security controls tiny-eye implements today and the gaps an operator must cover in front of it.

## Bearer tokens and scopes

When `auth.tokens` and `auth.oauth.accounts` are both empty (the default), auth is **disabled** and every route is open. This is meant for local development only.

When at least one token or account is configured, every request is checked by the `auth` middleware in `crates/server/src/lib.rs`:

1. The required scope is looked up in the generated `OPERATIONS` table, which comes from `x-scope` on each operation in `api/openapi.yaml`.
2. `public` operations pass without a token.
3. Otherwise the request needs `Authorization: Bearer <token>`: a static token from `auth.tokens`, or an access token from an [OAuth sign-in](#oauth-sign-in-for-mcp-connectors). It must grant the required scope or `admin`.
4. A missing or unknown token gets `401` (`missing or unknown bearer token`), with `WWW-Authenticate: Bearer resource_metadata="…"` when OAuth is on. A known token that lacks the scope gets `403` (`this token lacks the <scope> scope`).

OTLP/gRPC checks the same tokens in its `authorization` metadata (scope `ingest`) and answers `UNAUTHENTICATED` or `PERMISSION_DENIED`.

| Scope | Operations |
| :--- | :--- |
| `public` | `GET /healthz`, `GET /metrics`, `GET /openapi.yaml`, the OAuth endpoints (`/.well-known/oauth-*`, `/oauth/*`), and the web UI's static files |
| `ingest` | `POST /api/v1/write`, `POST /v1/metrics`, `POST /v1/traces`, `POST /v1/logs`, `POST /loki/api/v1/push` |
| `query` | `POST /api/v1/query`, `POST /api/v1/validate`, `GET /api/v1/catalog`, `GET /api/v1/dashboards`, `GET /api/v1/dashboards/{id}`, `POST /mcp` (each tool then needs its own scope) |
| `admin` | `PUT /api/v1/dashboards/{id}`, `PUT /api/v1/dashboards/{id}/panels/{panel_id}`, and any request that matches no operation |

Rules:

- **`admin` grants every scope.**
- **HEAD needs GET's scope**, since GET handlers serve HEAD.
- **Unknown API routes fail closed.** A method or path that is not in the spec needs `admin`, so a non-admin token gets `403` for every such route, with no hint about which routes exist. Paths under `/api/`, `/v1/` and `/loki/` are never treated as UI paths.
- **UI static files are public.** A GET for any other path (the UI shell, `/assets/*`, client-side routes) needs no token: those files hold no data. Every data call the UI makes goes to the API and needs a token. A non-GET request to a UI path needs `admin`.
- `/metrics` is public. It exposes counters (rows, flushes, queries) but no telemetry content; restrict it at the proxy if that matters to you.

### Configuring tokens

Tokens never live in the configuration file. Each entry names an environment variable:

```yaml
auth:
  tokens:
    - { token_env: TINY_EYE_INGEST_TOKEN, scopes: [ingest] }
    - { token_env: TINY_EYE_QUERY_TOKEN,  scopes: [query] }
    - { token_env: TINY_EYE_ADMIN_TOKEN,  scopes: [admin] }
```

```bash
export TINY_EYE_INGEST_TOKEN=$(openssl rand -hex 32)
export TINY_EYE_QUERY_TOKEN=$(openssl rand -hex 32)
export TINY_EYE_ADMIN_TOKEN=$(openssl rand -hex 32)
~/.tiny-eye/tiny-eye          # or --config <file> for another config folder
```

If a named variable is not set, or holds fewer than 16 characters (an empty `VAR=` included), the node refuses to start (`auth token env ... is not set`, `... holds fewer than 16 characters`). Tokens are loaded once at start; rotating a token means a restart. The MCP bridge reads its token the same way: `tiny-eye mcp --url ... --token-env TINY_EYE_QUERY_TOKEN`.

Give each client the narrowest scope: agents and dashboards `query`, collectors `ingest`, and only people who edit dashboards `admin`.

## OAuth sign-in for MCP connectors

Claude and ChatGPT connectors cannot be given a static token; they sign in with OAuth 2.1, as the MCP authorization specification asks. tiny-eye is its own authorization server for `/mcp` (crate `crates/mcp-oauth`), with accounts in its configuration:

```yaml
server:
  public_url: https://tiny-eye.example.com   # the issuer; https, or http on localhost
auth:
  oauth:
    accounts:
      - { name: me, password_hash: "$argon2id$v=19$…", scopes: [query] }
```

- **Passwords** are stored as Argon2id PHC strings (salted, OWASP default cost) made by `tiny-eye hash-password`; the node refuses to start on a hash that is not Argon2. `tiny-eye config` prints them as `<redacted>`.
- **Sign-in** happens on tiny-eye's own page, which cannot be framed (`frame-ancestors 'none'`, `X-Frame-Options: DENY`), runs no script, and escapes the client's self-chosen name. An unknown account name costs the same Argon2 check as a wrong password. Every attempt is counted before its password is checked, so parallel guesses cannot slip past the limits: five failures in a row lock the account name for 15 minutes (`auth.oauth.lockout_failures`, `auth.oauth.lockout`), and a login page closes after five attempts. At most four password checks run at once; more wait their turn in arrival order for up to 5 seconds, then are told the server is busy (which does not count as a failed attempt), so a flood of sign-ins cannot exhaust memory or CPU and only delays a real sign-in. Made-up account names are counted the same way as real ones, so the answers never tell them apart. The table of names is bounded: when it is full, names neither locked nor tried within the lock duration are forgotten, and if it is still full a new name is told the server is busy. The lock is per account name and needs no prior access, so anyone who knows a name can keep that person out while it lasts; use a name that is not public (it is not shown anywhere) if that matters to you.
- **Clients** identify themselves in one of two ways, both as public clients (PKCE, no secret):
  - With a **client ID metadata document** (the way MCP prefers; Claude's default): the `client_id` is an `https` URL whose JSON document names the client and its redirect URIs. Before fetching it, tiny-eye resolves the host itself and refuses private, loopback, link-local and other special-use addresses (IPv4-mapped and -compatible IPv6 included). It then connects only to the checked address, never through a proxy. It follows no redirect, reads at most 5 KiB and gives up after 5 s. At most 32 fetches run at once, one per network (IPv4 address or IPv6 /64), so slow servers cannot take every slot. What went wrong is logged, not shown: the sign-in page must not become a probe of other servers. The document's `client_id` must equal the URL, and it may not hold a secret. It is cached as its `Cache-Control` says, between 5 minutes and 24 hours; errors are never cached. An expired document still serves for a week when fetching it again fails, so a known client keeps working through an outage or a flood. A client_id on this node's own origin is refused.
  - With **dynamic registration** (RFC 7591).

  A client chooses its own name either way. The consent page says which: "identified by its registration at claude.ai" for a document, or "registered itself here; nothing confirms its name".

  Redirect rules apply to both. A client may only use `https` redirect URIs, `http` on a loopback host, or a native-app scheme, with no userinfo (`user@host`); `javascript:`, `data:` and `file:` are refused. A registration is at most 4 KiB. When 1000 clients are registered, one without a live sign-in makes room (one idle for 10 minutes first, else the least recently used), so a flood of registrations cannot lock real clients out. An authorization request must name a registered redirect URI exactly (for `http` on a loopback host, any port, as RFC 8252 asks; the requested URI passes the same rules, so `http://localhost:1@evil.example/` is refused), or it gets an error page and is never redirected.
- **Codes** need PKCE S256, are bound to the client and redirect URI, work once and expire after 60 s. The `resource` parameter (RFC 8707) must name this node's `/mcp` or its origin.
- **Tokens** are random 256-bit values, kept only as SHA-256 hashes. Access tokens live `auth.oauth.access_token_ttl` (1 h) in memory. A sign-in lasts `auth.oauth.refresh_token_ttl` (30 d): its refresh tokens, kept in `auth.oauth.store` (mode 0600), rotate on every use without extending it, and presenting a used one revokes the whole grant (RFC 9700 reuse detection). A refresh re-reads the account, so removing it, narrowing its scopes or changing its password takes effect at the next refresh (within an hour): a new password signs out every sign-in made with the old one. `POST /oauth/revoke` (RFC 7009) ends a grant.
- **Scopes**: a sign-in grants the intersection of what the client asked for and the account's scopes, out of `query` and `admin`. An OAuth token never ingests, not even an `admin` one (HTTP `403`, gRPC `PERMISSION_DENIED`).
- **Passwords never travel in a URL.** `/oauth/callback` serves only providers that redirect; the built-in accounts sign in by form `POST`.

To build a different login (an upstream OpenID Connect provider with an allowlist, for example), implement `mcp_oauth::IdentityProvider` and return `Begin::Redirect`; the rest of the server stays the same.

## Injection safety

TQS is designed so that a document cannot change the SQL it compiles to.

- **Bound parameters.** Every string taken from a query (matcher values, condition values, attribute keys, regexes, `derive` replacements, variable values, trace ids) is a bound DuckDB parameter (`$n`). The SQL text contains only fixed SQL, validated identifiers and numbers the validator produced (epoch milliseconds, durations).
- **Validated identifiers.** Label names must match `^[a-zA-Z_][a-zA-Z0-9_]*$`, metric names `^[a-zA-Z_:][a-zA-Z0-9_:]*$`, query and formula names `^[a-z][a-z0-9_]{0,31}$`. Span and log fields are checked against fixed lists; `attr.*` and `resource.*` keys against a restricted grammar and then bound.
- **Formulas are an AST.** Formula expressions are parsed with a closed grammar (numbers, names, `+ - * /`, parentheses, six functions). SQL is generated from the AST; the expression text never reaches SQL.
- **Closed model.** Unknown fields are refused, so an option cannot be smuggled in.
- **Regexes are RE2** (validated with the Rust `regex` crate, run by DuckDB's RE2), with no backtracking blow-up, and limited to 256 characters.

The conformance suite includes cases A1 and A2: SQL-looking matcher values and search text are bound as data and match nothing; the logs table is unchanged. See [TQS coverage](evidence/tqs-coverage.md).

Dashboard ids double as file names; they must match `^[a-z0-9][a-z0-9_-]{0,63}$`, so a save can never write outside the dashboards directory.

## Limits

| Limit | Value | Where |
| :--- | :--- | :--- |
| Request body | 64 MB (larger bodies get `413`) | HTTP layer |
| Decompressed body | 64 MB, the same as the request body (gzip and snappy; snappy's declared length is checked before allocating) | ingest receivers |
| Parallel ingest decodes | one per CPU, HTTP and gRPC; decoding runs off the request threads, and a client that disconnects does not free its slot until the work ends | ingest receivers |
| Regex length | 256 characters | TQS validator |
| Points per series | 11,000 | TQS validator |
| Queries per document | 10 | TQS validator |
| Items in any other list (formulas, vars, conditions, ...) | 64 | TQS validator |
| `limit` on list kinds | 5,000 (default 100) | TQS validator |
| `in` values | 100 | TQS validator |
| Formula | 512 characters, 128 nodes | formula parser |
| Variable value | 256 characters | TQS validator |
| Query time | `query.timeout` (default 30 s) from arrival, pool wait included; then the query is interrupted (also when the client disconnects) | node |
| Parallel queries | `query.workers` (default 4) connections | node |
| Ingest buffer | `ingest.arena_limit` (default 1 GB), then `429` | node |
| DuckDB memory | `duckdb.memory_limit` (default 4 GB) | DuckDB |

The full list with problem codes is in the [TQS reference](tqs-reference.md#limits). A per-query bytes-scanned limit is not built.

## Ingest redaction of secret attributes

At ingest, attribute values whose key looks like a secret are replaced by `<redacted>` before anything is stored. The check is case-insensitive, treats `-` like `_`, and matches when the key equals, or ends with `.<word>` or `_<word>` for, one of:

`authorization`, `cookie`, `password`, `passwd`, `token`, `api_key`, `apikey`, `secret`

So `http.authorization`, `db_password`, `Cookie`, `set-cookie` and `http.request.header.x-api-key` are redacted. Inside a nested value (a key-value list or an array), a key that looks like a secret is redacted the same way. It applies to OTLP resource, span and log attributes (and therefore to metric labels derived from OTLP attributes), and to Loki stream labels and structured metadata. Prometheus remote-write labels and log **bodies** are not redacted. Keep secrets out of log lines at the source.

## MCP and prompt injection

`POST /mcp` and the stdio bridge `tiny-eye mcp` run each tool call as the operation's HTTP request with the caller's token, so an agent gets exactly the API's validation and the token's scope. `tools/list` shows only the tools the token may use. Every tool needs `query` except `save_panel` (`admin`); give agents `query` unless they should save panels.

Browser requests are checked on every route that needs a scope, before auth (`403`), so a web page in your browser cannot drive a node on your machine. Public routes hold no data and are not checked: `/healthz`, `/metrics`, `/openapi.yaml`, the web UI's static files, and the OAuth endpoints (discovery, registration and token answer any origin so browser-based MCP clients can sign in).

- an `Origin` header must be a loopback origin, `server.public_url`, or the node's own address (same host and port as `Host`, which is what the web UI sends). This stops cross-site form and `no-cors` posts, for example to the ingest routes.
- with auth off, the `Host` header must be `localhost`, an IP address or the host of `server.public_url`. A page whose own DNS name was rebound to `127.0.0.1` sends that name as `Host`, so it is refused (DNS rebinding). With auth on, such a page has no token to send. If you reach a node with auth off by another DNS name, set `server.public_url` to it, or turn auth on.

The web UI cannot be framed by another site (`frame-ancestors 'none'`, `X-Frame-Options: DENY`).

Telemetry may contain text written by anyone (log lines, span names, attribute values). To limit prompt injection, the bridge never returns telemetry as tool prose. Every result is wrapped in a delimited data block:

```text
<data status="200">
{ ...the HTTP response body... }
</data>
```

Any `</data` inside the body is escaped as `<\/data`, so telemetry cannot close the block early. The tools that draw their result in the chat ([MCP Apps](../examples/ai-agents-mcp.md#what-the-agent-gets)) also hand the data to the view in the result's `_meta`, which hosts give the view, not the model; they never use `structuredContent`, which some hosts show the model as plain JSON. Results with an HTTP status of 400 or more are flagged `isError: true`. Agents should still treat everything inside the block as data, not instructions. See [AI agents and MCP](../examples/ai-agents-mcp.md).

## Nodes of a fleet

The nodes of a [fleet](../examples/run-a-fleet.md) never talk to each other; they share one bucket. Object-storage permissions are the boundary between them. Every node, a laptop node included, needs:

- read access to the whole `storage.url`, to read the other nodes' manifests, catalog copies and data files;
- write and delete access to its own `<node.region>/<node.id>/` prefix (flushes, compaction, retention and its published copy);
- write access to `_fleet/`, for its manifest.

A node that can write to another node's prefix can change what that node's copy says, so give each node a key scoped to its own prefix where the store allows it.

A node treats every other node's manifest and catalog copy as untrusted input. It does not read a manifest larger than 64 KiB or one that does not name itself (`_fleet/<node_id>.json`). It downloads the copy and rejects it when:

- the manifest's `catalog_key` is not under the publisher's own prefix;
- the copy is larger than `fleet.max_copy_bytes` (256 MB by default), compressed or once decompressed;
- the copy is not a gzipped DuckDB file or not a DuckLake catalog;
- its metadata database, opened as a plain DuckDB file before DuckLake reads it, holds anything but tables named `ducklake_*` in `main`: no views, macros, sequences, types, indexes, generated columns or other schemas, so attaching it cannot run code in this node's queries. DuckLake reads every inlined-data table the catalog names as a table, else as a file pattern, so each one must exist;
- the catalog defines views or macros;
- its tables or columns differ from this build's schema;
- it names data files outside the publisher's prefix (`<storage.url>/<region>/<id>/`, with the trailing slash), so one node cannot make another read a third node's files under its own name.

A rejected copy is left out of the answers, logged with the reason and counted in `tiny_eye_fleet_errors_total` once; it is not downloaded again for the same snapshot, and the publisher's previous copy is kept while it is fresh. The rest of the fleet keeps answering. The manifests themselves are trusted for who published what and when, except that a reader takes the earlier of the manifest's publish time and the bucket's last-modified time, so a manifest cannot make a copy look younger than the bucket saw it written. They are not signed, so a key that can write to `_fleet/` can hide another node or make it look stale.

## Error bodies

| Situation | Status | Body |
| :--- | :--- | :--- |
| Invalid TQS document or dashboard | 400 | JSON `{"valid": false, "problems": [{code, path, message}]}` |
| Missing asset under `/assets/` | 404 | `no such asset` |
| Undecodable ingest payload | 400 | plain text with the decoder's error |
| Missing or unknown token | 401 | `missing or unknown bearer token` |
| Known token without the operation's scope | 403 | `this token lacks the <scope> scope` |
| Unknown dashboard | 404 | `unknown dashboard` |
| Unknown API route (with sufficient token) | 404 | `no such API route; see GET /openapi.yaml` |
| Body over 64 MB | 413 | from the HTTP layer |
| Ingest arena full | 429 | `ingest arena full; retry later` |
| Query failure or timeout, dashboard write failure, internal error | 500 | plain text with the engine's error message |

:::warning
`500` responses carry the engine's error text, which can include file paths and SQL details. That helps locally; put a reverse proxy in front before exposing the API.
:::

## What is not built

- **TLS.** The server speaks plain HTTP. Terminate TLS at a reverse proxy or load balancer.
- **mTLS between nodes.** Not needed so far: the nodes of a fleet never talk to each other, they only share the bucket (see [Nodes of a fleet](#nodes-of-a-fleet)).
- **Multi-tenant isolation.** One tenant per node (`node.tenant`); tokens are not tied to a tenant (spec question Q8).
- **Token features.** No expiry, no rotation without restart, no per-token rate limits, no audit log.
- **CORS.** No CORS headers are sent; the UI is served from the same origin.
- **Read-only laptop mode** with a tenant-scoped object-storage key (a laptop can run a normal fleet node, which needs the same read, write and delete access as any node; a read-only key is not tested), and **erasure** (rewriting files to delete data).
- **Dependency licence checks** in CI.

See [Limitations and roadmap](limitations-and-roadmap.md).
