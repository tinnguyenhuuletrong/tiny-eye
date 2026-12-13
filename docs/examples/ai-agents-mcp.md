---
title: AI agents over MCP
description: Connect Claude Code, Cursor, or Claude and ChatGPT connectors (with OAuth sign-in) so an agent can explore, query and chart your telemetry.
sidebar_position: 4
---

Ask Claude or ChatGPT about your telemetry. tiny-eye is an [MCP](https://modelcontextprotocol.io)
server: the agent finds your metrics, writes and checks the queries, reads traces and logs, and
draws the answers in the chat.

![Claude.ai with the tiny-eye connector: the shop dashboard, a chart of requests by route, the slowest failed checkout's waterfall, error logs](../assets/claude-connector.gif)

## Pick your client

| Client | Setup | Sign-in | Charts in the chat |
| :--- | :--- | :--- | :--- |
| **Claude Code** (terminal) | [one command](#claude-code) | none on your machine | no, text answers |
| **Cursor, Claude Desktop, others** | [a JSON snippet](#cursor-claude-desktop-and-other-clients) (Claude Desktop: the stdio one) | none on your machine | where the client supports MCP Apps |
| **Claude.ai, ChatGPT** (web, desktop, mobile) | [4 steps](#claude-and-chatgpt-connectors): HTTPS, password, config, add | your account, in the browser | yes |

```mermaid
flowchart LR
  L[Claude Code · Cursor] -->|http://127.0.0.1:7070/mcp| N[tiny-eye node]
  W[Claude.ai · ChatGPT] -->|https + sign-in| P[HTTPS proxy or tunnel] --> N
```

## Claude Code

With a node running (`./tiny-eye`, `make run` or `make demo`):

```bash
claude mcp add --transport http tiny-eye http://127.0.0.1:7070/mcp
```

Check it with `claude mcp list`, then ask a question. If the node has static tokens, add
`--header "Authorization: Bearer $TINY_EYE_QUERY_TOKEN"`.

## Cursor, Claude Desktop and other clients

Clients that speak streamable HTTP, such as Cursor, take the URL:

```json
{ "mcpServers": { "tiny-eye": { "url": "http://127.0.0.1:7070/mcp" } } }
```

Clients that only start a command, such as Claude Desktop's config file, use the stdio bridge,
with an absolute path to the binary (Claude Desktop can also add tiny-eye as a
[connector](#claude-and-chatgpt-connectors), with charts):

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

With static tokens, add `"--token-env", "TINY_EYE_QUERY_TOKEN"` to `args` and the token to `env`
(the token then never appears on a command line).

`/mcp` accepts browser requests only from a loopback origin or from `server.public_url`, so a web
page you visit cannot drive your local node.

## Claude and ChatGPT connectors

A connector reaches your node over the internet, so the node needs HTTPS and a sign-in. Sign-in
is built in: tiny-eye checks accounts from its own config, with no identity provider to set up.

```mermaid
flowchart LR
  A[1. HTTPS URL] --> B[2. Hash a password] --> C[3. Config: URL + account] --> D[4. Add the connector] --> E[Sign in once, ask away]
```

**1. Get an HTTPS URL.** On a server, any TLS proxy, for example [Caddy](https://caddyserver.com):

```text
tiny-eye.example.com {
    reverse_proxy 127.0.0.1:7070
}
```

To try it from a laptop, a tunnel prints an HTTPS URL:

```bash
cloudflared tunnel --url http://127.0.0.1:7070    # prints https://<random>.trycloudflare.com
```

A quick tunnel gets a new URL every time it starts: pass it when you start the node (step 3),
there is no need to edit the file.

**2. Hash a password** (at least 12 characters). The config stores only a salted Argon2id hash:

```bash
~/.tiny-eye/tiny-eye hash-password            # installed binary; from a clone: cargo run -- hash-password
docker run --rm -it ghcr.io/tinnguyenhuuletrong/tiny-eye hash-password   # with Docker
# password: ********
# again: ********
# $argon2id$v=19$m=19456,t=2,p=1$MRMK0p2tN8s1lRY87vZRPQ$o2He3NN7…
```

**3. Configure and start the node.** Add this to the config, `~/.tiny-eye/tiny-eye.yaml`
(`/data/tiny-eye.yaml` in the container's volume):

```yaml
server:
  public_url: https://tiny-eye.example.com          # the URL from step 1
auth:
  oauth:
    accounts:
      - name: me
        password_hash: "$argon2id$v=19$m=19456,t=2,p=1$MRMK0p2t…"
        scopes: [query, admin]     # admin lets the agent save panels; leave it out for read-only
  tokens:
    - { token_env: TINY_EYE_INGEST_TOKEN, scopes: [ingest] }   # for your collectors
    - { token_env: TINY_EYE_ADMIN_TOKEN, scopes: [admin] }     # paste into the web UI's token prompt
```

Then create the two tokens and start it:

```bash
export TINY_EYE_INGEST_TOKEN=$(openssl rand -hex 24) TINY_EYE_ADMIN_TOKEN=$(openssl rand -hex 24)
~/.tiny-eye/tiny-eye
# with a quick tunnel, its current URL instead of the one in the file:
TINY_EYE__SERVER__PUBLIC_URL=https://<random>.trycloudflare.com ~/.tiny-eye/tiny-eye
```

:::warning[Accounts turn auth on]
With an account in the config, every API call needs a token: the web UI asks for one (paste
`$TINY_EYE_ADMIN_TOKEN`), and collectors send the ingest token
(`OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer $TINY_EYE_INGEST_TOKEN"`). Connectors never
get `ingest`.
:::

**4. Add the connector** with the URL `https://tiny-eye.example.com/mcp` and the default
settings:

| Client | Where |
| :--- | :--- |
| Claude | Customize → Connectors → Add custom connector |
| ChatGPT | Settings → Apps & Connectors → Advanced → Developer mode, then Create (authentication: OAuth) |
| Claude Code | `claude mcp add --transport http tiny-eye https://tiny-eye.example.com/mcp`, then `/mcp` to sign in |

The client opens tiny-eye's sign-in page. Sign in, allow access, and the client stays signed in
for 30 days, refreshing its tokens itself.

<details>
<summary>How the sign-in works, and what it guarantees</summary>

tiny-eye is an OAuth 2.1 server for its own `/mcp`. The client discovers it from the first `401`,
identifies itself (Claude by the URL of its published metadata document, others by registering),
and gets tokens through your browser:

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

- **The password stays on the page.** The connector only gets tokens, limited to the account's
  scopes.
- **Codes go only to registered addresses** (`https`, `http` on localhost, or an app scheme). Any
  other address gets an error page, never a redirect.
- **A stolen code is useless** without the PKCE verifier, and it works once, within a minute.
- **Each refresh token works once.** A reused one means it leaked: the whole sign-in is revoked.
- **Guessing is slow.** Five failures lock the account for 15 minutes (`auth.oauth.lockout`;
  it can also keep you out, so don't publish the account name).
- **Tokens are stored as hashes** in `auth.oauth.store` (mode 0600), so connectors stay signed in
  across restarts.

To sign everyone out, stop the node, delete the store file and start it again. To sign one
person out, change their password (or delete their account) and restart: their connectors must
sign in again within the hour. Details: [Security](../deep-dive/security.md).

</details>

## Try these prompts

With the [demo shop](demo-shop.md) running for a few minutes. To reproduce the recording at the
top (Claude.ai plus the demo shop), from a clone, in the shell where you exported the tokens:

```bash
make build && cp examples/demo/tiny-eye.yaml examples/demo/my-demo.yaml   # then append the server: and auth: blocks of step 3
TINY_EYE__SERVER__PUBLIC_URL=https://<random>.trycloudflare.com ./target/release/tiny-eye --config examples/demo/my-demo.yaml
OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer $TINY_EYE_INGEST_TOKEN" make demo-app   # another terminal
make demo-load                                                                            # a third
```

Then ask:

- "Show me the shop dashboard."
- "Which route of shop-api has the worst p99 latency right now, and why?"
- "Find the slowest failed checkout in the last 15 minutes and show me its spans."
- "What are the most common error log patterns, and which service do they come from?"

On your own data, start broad: "What services and metrics do you see?", then narrow down.

## What the agent gets

| Tool | Scope | Use | Drawn in the chat |
| :--- | :--- | :--- | :--- |
| `discover_telemetry_catalog` | query | Metric names with labels, services, span names, log volume (last 24 h) | |
| `run_tqs` | query | Run any TQS query | chart, stat, table, logs, traces or waterfall |
| `validate_tqs` | query | Check a query; every problem with its JSON path | |
| `get_trace_waterfall` | query | Every span of one trace, ordered and indented | waterfall |
| `search_logs` | query | Log lines by text, service, severity, trace id | log lines, each opening its trace |
| `list_dashboards`, `get_dashboard` | query | Dashboards and their panels, as working queries | the whole dashboard, with a time range picker |
| `save_panel` | admin | Save a query as a dashboard panel (rewrites the YAML file: commit it) | |

A token or account sees only the tools its scopes allow. The server also teaches the query
language: its `initialize` answer carries a primer, and it offers the
[query cookbook](query-cookbook.md), the [TQS reference](../deep-dive/tqs-reference.md) and
every dashboard as resources. Every input field: [MCP tools](../reference/mcp-tools.md).

**Charts in the chat** come from [MCP Apps](https://github.com/modelcontextprotocol/ext-apps):
the host shows a small page from tiny-eye (the web UI's own panels) under the answer. It has no
network access; for more data, such as a dashboard's panels, it asks the host to call a tiny-eye
tool, with your sign-in. Hosts without MCP Apps show the text answer only, which the model always
gets anyway.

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
