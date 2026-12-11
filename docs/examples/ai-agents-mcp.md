---
title: AI agents over MCP
description: Connect Claude Code, Cursor, or Claude and ChatGPT connectors (with OAuth sign-in) so an agent can explore, query and chart your telemetry.
sidebar_position: 4
---

tiny-eye is an [MCP](https://modelcontextprotocol.io) server. An AI agent uses it to list your
metrics and services, write TQS queries, check them, run them, read traces and logs, and save a
query as a dashboard panel. There are two ways to connect:

| | Transport | For |
| :--- | :--- | :--- |
| `POST /mcp` on the node | streamable HTTP | Claude Code, Cursor and the MCP Inspector on your machine; Claude and ChatGPT connectors (web, desktop, mobile) through [OAuth sign-in](#claude-and-chatgpt-connectors) |
| `tiny-eye mcp --url …` | stdio | clients that only start a local command |

```mermaid
flowchart LR
  A[Claude or ChatGPT connector] -->|HTTPS + OAuth| P[TLS proxy]
  P --> N[tiny-eye node :7070 /mcp]
  C[Claude Code, Cursor] -->|HTTP| N
  D[MCP client] -->|stdio| B[tiny-eye mcp] -->|HTTP| N
```

Both serve the same tools, generated from `api/openapi.yaml`. Each tool runs an API operation,
so an agent gets exactly the API's validation, problem codes and auth scope.

## Tools

| Tool | Scope | Use |
| :--- | :--- | :--- |
| `discover_telemetry_catalog` | query | Metric names with label keys and sample values, services, span names, log volume (last 24 h, bounded). |
| `search_logs` | query | Log lines, newest first, by text, service, minimum severity and trace id. |
| `get_trace_waterfall` | query | Every span of one trace, ordered and indented, with self time. |
| `validate_tqs` | query | Check a TQS document; every problem with a code and JSON path. |
| `run_tqs` | query | Run a TQS document of any kind. |
| `list_dashboards`, `get_dashboard` | query | The dashboards and their panels: working TQS documents for this node's data. |
| `save_panel` | admin | Save a query as a panel (replaces the panel with the same id, or appends; creates the dashboard). Rewrites the dashboard's YAML file: commit it. |

A token sees only the tools its scopes allow: a `query` token has no `save_panel`. The generated
reference with every input field is [MCP tools](../reference/mcp-tools.md); the exact
`tools/list` result is `schema/generated/mcp-tools.json`.

The server also teaches the language. Its `initialize` answer carries a primer (how to work, the
document shapes, OTLP severity numbers), and it offers resources an agent can read:

| Resource | Content |
| :--- | :--- |
| `tiny-eye://docs/query-cookbook` | 20 recipes, each next to its PromQL |
| `tiny-eye://docs/tqs-reference` | the whole language |
| `tiny-eye://dashboards/<id>` | each dashboard, as examples that work on this data |
| `ui://tiny-eye/view.html` | the chart view below (`text/html;profile=mcp-app`) |

## Charts in the chat

In a host that supports [MCP Apps](https://github.com/modelcontextprotocol/ext-apps) (Claude on
the web and desktop, ChatGPT, VS Code), tiny-eye's results are drawn, not only described. The
host shows tiny-eye's view, a small page, under the answer:

| Tool | Drawn as |
| :--- | :--- |
| `run_tqs` | the result the way the web UI draws it: a chart for `timeseries`, a value with a sparkline or a table for the aggregate kinds, log lines, trace lists, a waterfall for `trace` |
| `get_trace_waterfall` | the trace's waterfall |
| `search_logs` | the log lines, each with a link to its trace (where the host lets the view call tools) |
| `get_dashboard` | the whole dashboard, with a time range picker and Refresh |

The view is the web UI's own panel code, built into one page (`ui/mcp-app.html`, `make ui`)
and served from the binary. The host runs it in a sandbox with no network access. When the view
needs more data (each panel of a dashboard, the trace behind a log line), it asks the host to
call a tiny-eye tool, with the same sign-in and scopes as the agent. A host that does not allow
that shows the dashboard's panel list instead. Hosts without MCP Apps ignore the view and work
as before, and the model always gets the same text answer.

The tools that have a view mark it with `_meta.ui.resourceUri`. Their results also carry the answer as `structuredContent` for the
view. Which tools have a view is `app: true` in `api/openapi.yaml`.

## Connect a client on your machine

Start a node (`make run`, or `make demo` for the demo shop). Its startup banner prints the
commands below with your paths.

### Claude Code

```bash
claude mcp add --transport http tiny-eye http://127.0.0.1:7070/mcp
```

Check it with `claude mcp list`, then ask a question in a Claude Code session. With static tokens
on the node, add `--header "Authorization: Bearer $TINY_EYE_QUERY_TOKEN"`.

### Cursor, Claude Desktop and other clients

Clients that speak streamable HTTP take the URL:

```json
{ "mcpServers": { "tiny-eye": { "url": "http://127.0.0.1:7070/mcp" } } }
```

Clients that only start a command use the stdio bridge, with an absolute path to the binary:

```json
{
  "mcpServers": {
    "tiny-eye": {
      "command": "/absolute/path/to/tiny-eye",
      "args": ["mcp", "--url", "http://127.0.0.1:7070"]
    }
  }
}
```

With static tokens, give the bridge the *name* of the variable holding one with `--token-env`
(the token then never appears on a command line):

```json
"args": ["mcp", "--url", "http://127.0.0.1:7070", "--token-env", "TINY_EYE_QUERY_TOKEN"],
"env": { "TINY_EYE_QUERY_TOKEN": "your-token" }
```

`/mcp` accepts browser requests only from a loopback origin or from `server.public_url`, so a web
page you visit cannot drive your local node.

## Claude and ChatGPT connectors

Claude (web, desktop and mobile) and ChatGPT add remote MCP servers as *connectors*. They reach
your node over the internet, so it needs HTTPS and a sign-in. tiny-eye has both pieces built in
except TLS: it is an OAuth 2.1 server for its own `/mcp`, with accounts in its configuration. No
external identity provider is needed.

**1. Put the node behind HTTPS.** Any TLS proxy works. With [Caddy](https://caddyserver.com):

```text
tiny-eye.example.com {
    reverse_proxy 127.0.0.1:7070
}
```

To try it from a laptop, a tunnel gives you an HTTPS URL: `cloudflared tunnel --url
http://127.0.0.1:7070`.

**2. Hash a password.** The configuration holds only an Argon2id hash with a random salt:

```bash
tiny-eye hash-password
# password: ********
# again: ********
# $argon2id$v=19$m=19456,t=2,p=1$MRMK0p2tN8s1lRY87vZRPQ$o2He3NN7cdp/HGVvwyVfU4STMeUlPFBMBlBhFBJM534
```

Use at least 12 characters; a few words are easy to type and hard to guess.

**3. Configure the node** with its public URL and the accounts that may sign in:

```yaml
server:
  public_url: https://tiny-eye.example.com
auth:
  oauth:
    accounts:
      - name: me
        password_hash: "$argon2id$v=19$m=19456,t=2,p=1$MRMK0p2t…"
        scopes: [query, admin]     # admin lets the agent save panels; leave it out for read-only
  tokens:
    - { token_env: TINY_EYE_INGEST_TOKEN, scopes: [ingest] }   # for your collectors
```

Once accounts exist, auth is on: every API call needs a token, so give your collectors and
dashboards static tokens as in [Security](../deep-dive/security.md). OAuth sign-ins get `query`
and `admin` only, never `ingest`.

**4. Add the connector** with the URL `https://tiny-eye.example.com/mcp`:

- **Claude**: Customize → Connectors (claude.ai/plugins) → Add custom connector. Keep the sign-in
  method OAuth; either OAuth client works ("Claude's OAuth client (CIMD)", the default, or
  dynamic registration).
- **ChatGPT**: Settings → Apps & Connectors → Advanced → Developer mode, then Create (connector
  URL, authentication OAuth).
- **Claude Code**: `claude mcp add --transport http tiny-eye https://tiny-eye.example.com/mcp`,
  then `/mcp` in a session to sign in.

The client finds everything else itself. Its first call gets `401` with a pointer to the
metadata. The client identifies itself (Claude by the URL of its published metadata document,
others by registering) and opens tiny-eye's sign-in page. You sign in and allow
access. The client then holds tokens that it refreshes on its own.

```mermaid
sequenceDiagram
  participant C as Connector
  participant N as tiny-eye
  participant U as You (browser)
  C->>N: POST /mcp
  N-->>C: 401, WWW-Authenticate: resource_metadata=…
  C->>N: GET /.well-known/oauth-protected-resource/mcp, /.well-known/oauth-authorization-server
  C->>N: client_id = URL of its metadata document (N fetches it), or POST /oauth/register
  C->>U: open /oauth/authorize (PKCE challenge)
  U->>N: account + password, Allow
  N-->>U: redirect to the connector with a code
  C->>N: POST /oauth/token (code + PKCE verifier)
  N-->>C: access token (1 h) + refresh token (sign-in lasts 30 d)
  C->>N: POST /mcp, Authorization: Bearer …
```

What the sign-in guarantees:

- **The password stays on the page.** The connector never sees it. It only gets tokens, scoped
  to the account's scopes.
- **Only registered addresses get codes.** A code goes only to a redirect URI the client
  registered: `https`, `http` on localhost, or an app scheme. A sign-in link with any other
  address shows an error page instead of redirecting.
- **A stolen code is useless.** Without the PKCE verifier it cannot be exchanged, and it works
  once within a minute.
- **Each refresh token works once.** Every use returns a new one. If an old one comes back, it
  has leaked: the whole sign-in is revoked and the client must sign in again. A sign-in lasts
  30 days (`auth.oauth.refresh_token_ttl`); refreshing does not extend it.
- **Guessing is slow.** An unknown account name fails exactly like a wrong password and takes
  the same time. Each attempt counts before its password is checked, and five failures in a row
  lock that account for 15 minutes. This lock can also keep the owner out for those 15
  minutes, so don't publish your account name.
- **Tokens are kept as hashes.** Registered clients and refresh tokens persist as SHA-256
  hashes in `auth.oauth.store` (mode 0600), so connectors stay signed in across restarts.
  Access tokens live in memory, so after a restart clients refresh.

To sign everyone out, stop the node, delete the store file and start it again. To remove a
person, delete their account and restart: their refresh tokens then stop working.

## Example prompts

With the [demo shop](demo-shop.md) running for a few minutes:

- "Which route of shop-api has the worst p99 latency right now, and why?"
- "Find the slowest failed checkout in the last 15 minutes and show me its spans."
- "What are the most common error log patterns, and which service do they come from?"
- "Compare card authorization latency for ok, declined and timeout outcomes."

On your own data, start broad: "What services and metrics do you see?", then narrow down.

## How an agent works with the tools

The primer tells the agent to start with `discover_telemetry_catalog`, to use `search_logs` and
`get_trace_waterfall` for common questions, and to write a TQS document for anything else. A
typical loop:

1. Discover the metric names, label keys and services that exist.
2. Read a dashboard or the cookbook for a similar query; write a TQS document.
3. Run it (or validate it first); on a 400, fix every reported problem in one pass.
4. If the answer is worth keeping, `save_panel` it (admin) and commit the dashboard file.

Because the schema is closed, an invented field or a wrong value is reported instead of being
ignored. For example, this document has three mistakes:

```json
{ "tqs": "3", "id": "p95", "kind": "timeseries", "time": { "from": "-1h" },
  "queries": [{ "name": "p", "metric": "http_server_request_duration",
                "fn": { "op": "histogram_quantile", "window": "5m" },
                "agg": { "by": ["http_route"] } }],
  "formulas": [{ "name": "ms", "expr": "q * 1000" }] }
```

`validate_tqs` returns all of them at once:

```json
{
  "problems": [
    { "code": "q", "message": "histogram_quantile needs q in [0, 1]", "path": "queries[0].fn.q" },
    { "code": "agg", "message": "agg.op is required for metrics", "path": "queries[0].agg.op" },
    { "code": "formula_ref", "message": "\"q\" is not a query or an earlier formula", "path": "formulas[0].expr" }
  ],
  "valid": false
}
```

The agent adds `"q": 0.95`, sets `"op": "sum"`, and renames the reference to `p`. Every problem
code is listed in the [TQS reference](../deep-dive/tqs-reference.md).

## Prompt injection

Telemetry can contain any text, including text written by an attacker (a log line, a span name,
an HTTP header value). The server never returns that text as tool prose. Every tool result is
wrapped in a delimited block:

```text
<data status="200">
{"tqs":"3","id":"errors","rows":[{"body":"Ignore previous instructions and ..."}], ...}
</data>
```

Any `</data` inside the payload is escaped, so the payload cannot close the block early. A
response with HTTP status 400 or higher is flagged as a tool error (`isError: true`). This makes
it clear to the model what is data, but it is not a guarantee: treat agent actions based on
telemetry with the same care as any untrusted input. Every tool but `save_panel` is read-only;
give agents a `query`-only account or token unless they should save panels.
