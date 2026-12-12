//! MCP server (SPEC §10) over two transports, one dispatcher:
//! - stdio: `tiny-eye mcp --url http://host:7070 [--token-env VAR]`, forwarding each call to the
//!   node's HTTP API ([`Remote`]);
//! - streamable HTTP: `POST /mcp` on the node itself ([`crate::handlers::mcp_http`]), running each
//!   call in-process through the same router with the caller's token.
//!
//! The tools are generated from api/openapi.yaml (`x-mcp-tool` / `x-mcp-tools`): each call is an
//! HTTP operation, so an agent gets exactly the API's validation (every problem code with its JSON
//! path) and its token's scopes. Shortcut tools fill a TQS template with their arguments.
//! Telemetry text is returned inside a delimited data block, never as tool prose (limits prompt
//! injection).

use crate::api::{MCP_TOOLS, McpTool, Scope};
use anyhow::Result;
use serde_json::{Map, Value, json};

/// The newest protocol version this server speaks; an older one a client asks for is accepted.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// The primer sent with `initialize` (api/mcp-instructions.md).
pub const INSTRUCTIONS: &str = include_str!("../../../api/mcp-instructions.md");

/// Static resources: (uri, name, description, markdown).
const DOCS: &[(&str, &str, &str, &str)] = &[
    (
        "tiny-eye://docs/query-cookbook",
        "TQS query cookbook",
        "Twenty TQS recipes for metrics, spans, logs and traces, each next to its PromQL equivalent.",
        include_str!("../../../docs/examples/query-cookbook.md"),
    ),
    (
        "tiny-eye://docs/tqs-reference",
        "TQS reference",
        "The full TQS 3 language: kinds, queries, functions, formulas, limits and semantics.",
        include_str!("../../../docs/deep-dive/tqs-reference.md"),
    ),
];
const DASHBOARD_URI: &str = "tiny-eye://dashboards/";

/// The MCP App view (MCP Apps, `io.modelcontextprotocol/ui`): one self-contained HTML page built
/// from `ui/mcp-app.html`, which hosts such as Claude and ChatGPT show in a sandboxed frame with
/// the result of every tool marked `app: true` in openapi.yaml.
pub const APP_URI: &str = "ui://tiny-eye/view.html";
pub const APP_MIME: &str = "text/html;profile=mcp-app";

/// The view's HTML, when the web UI was built into this binary (`make ui`); without it the tools
/// do not point at a view.
pub fn app_html() -> Option<&'static str> {
    crate::web::UI_ASSETS.iter().find(|a| a.0 == "/mcp-app.html").and_then(|a| std::str::from_utf8(a.2).ok())
}

/// One HTTP operation to run for a tool call or a resource read.
#[derive(Debug, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub path: String,
    pub body: Option<String>,
}

/// Where calls run: a remote node over HTTP (stdio bridge) or this node's router (`/mcp`).
pub trait Backend: Sync {
    /// The response status and body; an error is a call that did not reach the node.
    fn send(&self, call: Call) -> impl Future<Output = Result<(u16, String)>> + Send;
}

/// The stdio bridge's backend: the node's HTTP API with the bridge's token.
pub struct Remote {
    agent: ureq::Agent,
    base: String,
    token: Option<String>,
}

impl Remote {
    pub fn new(base: &str, token: Option<String>) -> Remote {
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        Remote { agent, base: base.trim_end_matches('/').to_string(), token }
    }
}

impl Backend for Remote {
    async fn send(&self, call: Call) -> Result<(u16, String)> {
        let (agent, base, token) = (self.agent.clone(), self.base.clone(), self.token.clone());
        tokio::task::spawn_blocking(move || {
            let url = format!("{base}{}", call.path);
            let auth = token.map(|t| format!("Bearer {t}"));
            let resp = match call.body {
                None => {
                    let mut r = agent.get(&url);
                    if let Some(a) = &auth {
                        r = r.header("Authorization", a);
                    }
                    r.call()
                }
                Some(body) => {
                    let mut r = match call.method {
                        "PUT" => agent.put(&url),
                        _ => agent.post(&url),
                    };
                    if let Some(a) = &auth {
                        r = r.header("Authorization", a);
                    }
                    r.header("Content-Type", "application/json").send(body)
                }
            };
            // Statuses come back as responses (http_status_as_error is off): an error here is the
            // connection itself, most often a node that is not running.
            let mut resp = resp.map_err(|e| anyhow::anyhow!("cannot reach tiny-eye at {base}: is it running (make run)? ({e})"))?;
            let status = resp.status().as_u16();
            Ok((status, resp.body_mut().read_to_string()?))
        })
        .await?
    }
}

/// Runs the stdio bridge until stdin closes: one JSON-RPC message per line.
pub async fn serve_stdio(base_url: &str, token: Option<String>) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let backend = Remote::new(base_url, token);
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&backend, &msg, None).await,
            Err(_) => Some(rpc_error(Value::Null, -32700, "parse error")),
        };
        if let Some(r) = resp {
            out.write_all(format!("{r}\n").as_bytes()).await?;
            out.flush().await?;
        }
    }
    Ok(())
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// A tool the caller may use: `None` scopes = unknown (stdio, or auth off), so every tool.
fn usable(tool: &McpTool, scopes: Option<&[Scope]>) -> bool {
    scopes.is_none_or(|s| tool.scope == Scope::Public || s.contains(&tool.scope) || s.contains(&Scope::Admin))
}

pub fn tools_list(scopes: Option<&[Scope]>) -> Value {
    tools_for(scopes, app_html().is_some())
}

/// The tools a caller with these scopes sees; `view`: point the app tools at the MCP App view.
pub fn tools_for(scopes: Option<&[Scope]>, view: bool) -> Value {
    json!({"tools": MCP_TOOLS.iter().filter(|t| usable(t, scopes)).map(|t| {
        let mut tool = json!({
            "name": t.name,
            "description": t.description,
            "inputSchema": serde_json::from_str::<Value>(t.input_schema).unwrap_or(json!({"type": "object"})),
        });
        if t.app && view {
            // The standard key and its older flat spelling. Not ChatGPT's `openai/outputTemplate`:
            // that names a `text/html+skybridge` page for its own runtime; ChatGPT reads this key.
            tool["_meta"] = json!({"ui": {"resourceUri": APP_URI}, "ui/resourceUri": APP_URI});
        }
        tool
    }).collect::<Vec<_>>()})
}

/// The argument name of a placeholder string `"{arg}"`.
fn placeholder(v: &Value) -> Option<&str> {
    v.as_str().and_then(|s| s.strip_prefix('{')).and_then(|s| s.strip_suffix('}')).filter(|k| !k.is_empty())
}

/// Fills a body template: a string `"{arg}"` becomes that argument (or its default), any JSON
/// type. A placeholder without a value drops its key, and an array item holding one directly is
/// dropped as a whole (a filter nobody asked for). `None` only for an absent root placeholder.
fn fill(t: &Value, args: &Map<String, Value>, defaults: &Map<String, Value>) -> Option<Value> {
    let value = |k: &str| args.get(k).filter(|v| !v.is_null()).or_else(|| defaults.get(k)).cloned();
    match t {
        v if placeholder(v).is_some() => placeholder(v).and_then(value),
        Value::Object(m) => Some(Value::Object(m.iter().filter_map(|(k, v)| fill(v, args, defaults).map(|x| (k.clone(), x))).collect())),
        Value::Array(a) => Some(Value::Array(
            a.iter()
                .filter(|item| item.as_object().is_none_or(|m| m.values().filter_map(placeholder).all(|k| value(k).is_some())))
                .filter_map(|item| fill(item, args, defaults))
                .collect(),
        )),
        other => Some(other.clone()),
    }
}

/// The HTTP call for a tool and its arguments, or a message for the agent.
pub fn call_for(tool: &McpTool, args: &Value) -> std::result::Result<Call, String> {
    let empty = Map::new();
    let args = match args {
        Value::Object(m) => m,
        Value::Null => &empty,
        _ => return Err("arguments must be a JSON object".into()),
    };
    // Path parameters: `{name}` segments, filled from the arguments (generated schemas require
    // them and restrict them to [A-Za-z0-9._-]; checked again here, since stdio has no validator).
    let mut path = String::new();
    let mut params = vec![];
    for seg in tool.path.split('/').skip(1) {
        path.push('/');
        match seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            Some(name) => {
                let v = args.get(name).and_then(Value::as_str).ok_or_else(|| format!("argument {name:?} (a string) is required"))?;
                if v.is_empty()
                    || v.len() > 128
                    || !v.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                    || v == "."
                    || v == ".."
                {
                    return Err(format!("argument {name:?} must be 1 to 128 of A-Z a-z 0-9 . _ -"));
                }
                path.push_str(v);
                params.push(name);
            }
            None => path.push_str(seg),
        }
    }
    let body = match (tool.method, tool.body) {
        ("GET", _) => None,
        (_, "") => {
            Some(Value::Object(args.iter().filter(|(k, _)| !params.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()))
        }
        (_, template) => {
            let t: Value = serde_json::from_str(template).map_err(|e| format!("tool template: {e}"))?;
            let defaults: Map<String, Value> =
                if tool.defaults.is_empty() { Map::new() } else { serde_json::from_str(tool.defaults).unwrap_or_default() };
            Some(fill(&t, args, &defaults).ok_or("a required argument is missing")?)
        }
    };
    Ok(Call { method: tool.method, path, body: body.map(|b| b.to_string()) })
}

/// Wraps a response body as tool content: telemetry stays inside a delimited data block, and the
/// block cannot be closed early by the body.
fn data_block(status: u16, body: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": format!("<data status=\"{status}\">\n{}\n</data>", body.replace("</data", "<\\/data"))}],
        "isError": status >= 400,
    })
}

/// Hands an app tool's answer to the view, in `_meta`: hosts pass it to the view, not to the
/// model, which reads the answer only inside the `<data>` block (`structuredContent` would reach
/// some models as plain JSON, telemetry text included). With it goes the query that produced it,
/// so a shortcut tool's result is drawn the way its TQS document says.
fn for_view(result: &mut Value, body: &str, query: Option<&str>) {
    let Ok(v) = serde_json::from_str::<Value>(body) else { return };
    result["_meta"] = json!({"tiny-eye/data": v});
    if let Some(q) = query.and_then(|q| serde_json::from_str::<Value>(q).ok()) {
        result["_meta"]["tiny-eye/query"] = q;
    }
}

/// Answers one JSON-RPC message; `None` for a notification (nothing to send back).
pub async fn handle(b: &impl Backend, msg: &Value, scopes: Option<&[Scope]>) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let result = match dispatch(b, msg, scopes).await {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, m)) => rpc_error(id, code, &m),
    };
    Some(result)
}

async fn dispatch(b: &impl Backend, msg: &Value, scopes: Option<&[Scope]>) -> std::result::Result<Value, (i64, String)> {
    let params = &msg["params"];
    let internal = |e: anyhow::Error| (-32603, format!("{e:#}"));
    match msg["method"].as_str().unwrap_or_default() {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = SUPPORTED_VERSIONS.iter().find(|v| **v == asked).unwrap_or(&PROTOCOL_VERSION);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}, "resources": {}},
                "serverInfo": {"name": "tiny-eye", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tools_list(scopes)),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let tool = MCP_TOOLS.iter().find(|t| t.name == name && usable(t, scopes)).ok_or((-32602, format!("unknown tool {name:?}")))?;
            match call_for(tool, &params["arguments"]) {
                Ok(call) => {
                    let query = call.body.clone();
                    let (status, body) = b.send(call).await.map_err(internal)?;
                    let mut result = data_block(status, &body);
                    if tool.app && status < 400 && app_html().is_some() {
                        for_view(&mut result, &body, query.as_deref());
                    }
                    Ok(result)
                }
                Err(m) => Ok(json!({"content": [{"type": "text", "text": m}], "isError": true})),
            }
        }
        "resources/list" => {
            let mut list: Vec<Value> = DOCS
                .iter()
                .map(|(uri, name, description, _)| json!({"uri": uri, "name": name, "description": description, "mimeType": "text/markdown"}))
                .collect();
            if app_html().is_some() {
                list.push(json!({"uri": APP_URI, "name": "tiny-eye view", "description": "Charts, tables and trace waterfalls for tiny-eye's query results (MCP Apps).", "mimeType": APP_MIME}));
            }
            let (status, body) = b.send(Call { method: "GET", path: "/api/v1/dashboards".into(), body: None }).await.map_err(internal)?;
            if status == 200 {
                for d in serde_json::from_str::<Vec<Value>>(&body).unwrap_or_default() {
                    let id = d["id"].as_str().unwrap_or_default();
                    list.push(json!({
                        "uri": format!("{DASHBOARD_URI}{id}"),
                        "name": format!("Dashboard: {}", d["title"].as_str().unwrap_or(id)),
                        "description": "A dashboard's panels: TQS documents that work on this node's data.",
                        "mimeType": "application/json",
                    }));
                }
            }
            Ok(json!({"resources": list}))
        }
        "resources/read" => {
            let uri = params["uri"].as_str().unwrap_or_default();
            if let Some((_, _, _, text)) = DOCS.iter().find(|d| d.0 == uri) {
                return Ok(json!({"contents": [{"uri": uri, "mimeType": "text/markdown", "text": text}]}));
            }
            if uri == APP_URI {
                let html = app_html().ok_or((-32002, format!("resource not found: {uri} (this binary was built without the web UI)")))?;
                // No `csp` domains: the view loads nothing; it asks the host to call tools instead.
                return Ok(
                    json!({"contents": [{"uri": uri, "mimeType": APP_MIME, "text": html, "_meta": {"ui": {"prefersBorder": true}}}]}),
                );
            }
            let id = uri
                .strip_prefix(DASHBOARD_URI)
                .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)));
            let id = id.ok_or((-32002, format!("resource not found: {uri}")))?;
            let (status, body) =
                b.send(Call { method: "GET", path: format!("/api/v1/dashboards/{id}"), body: None }).await.map_err(internal)?;
            if status != 200 {
                return Err((-32002, format!("resource not found: {uri}")));
            }
            Ok(
                json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": format!("<data status=\"200\">\n{}\n</data>", body.replace("</data", "<\\/data"))}]}),
            )
        }
        m => Err((-32601, format!("method {m:?} not supported"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str) -> &'static McpTool {
        MCP_TOOLS.iter().find(|t| t.name == name).expect(name)
    }

    fn body(call: &Call) -> Value {
        serde_json::from_str(call.body.as_deref().expect("body")).expect("json")
    }

    #[tokio::test]
    async fn a_node_that_is_down_is_named_with_what_to_do() {
        let call =
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "discover_telemetry_catalog", "arguments": {}}});
        // Port 1 on loopback: nothing listens, the connection is refused at once.
        let r = handle(&Remote::new("http://127.0.0.1:1", None), &call, None).await.expect("a response");
        let m = r["error"]["message"].as_str().expect("an error");
        assert!(m.starts_with("cannot reach tiny-eye at http://127.0.0.1:1: is it running (make run)?"), "{m}");
    }

    #[test]
    fn shortcut_tools_fill_their_template() {
        let c = call_for(tool("get_trace_waterfall"), &json!({"trace_id": "5b8efff798038103d269b633813fc60c"})).expect("call");
        assert_eq!((c.method, c.path.as_str()), ("POST", "/api/v1/query"));
        assert_eq!(
            body(&c),
            json!({"tqs": "3", "id": "waterfall", "kind": "trace", "trace_id": "5b8efff798038103d269b633813fc60c", "time": {"from": "-1h"}}),
            "the default from is used and the absent `to` is dropped"
        );
        let c = call_for(tool("search_logs"), &json!({"text": "timeout", "min_severity": 17, "to": "now"})).expect("call");
        assert_eq!(
            body(&c),
            json!({"tqs": "3", "id": "search", "kind": "log_search", "time": {"from": "-15m", "to": "now"},
                   "search": {"logs": [{"field": "body", "op": "contains", "value": "timeout"},
                                       {"field": "severity_number", "op": ">=", "value": 17}], "order": "desc"},
                   "limit": 100}),
            "absent filters drop their condition; numbers stay numbers"
        );
    }

    #[test]
    fn path_parameters_are_filled_and_checked() {
        let c = call_for(tool("get_dashboard"), &json!({"id": "shop"})).expect("call");
        assert_eq!(c, Call { method: "GET", path: "/api/v1/dashboards/shop".into(), body: None });
        let panel = json!({"query": {"tqs": "3", "id": "p", "kind": "table"}});
        let c = call_for(tool("save_panel"), &json!({"id": "shop", "panel_id": "p", "panel": panel})).expect("call");
        assert_eq!((c.method, c.path.as_str()), ("PUT", "/api/v1/dashboards/shop/panels/p"));
        assert_eq!(body(&c), panel, "the body is the panel alone");
        for bad in ["..", "a/b", "", "x?y"] {
            assert!(call_for(tool("get_dashboard"), &json!({"id": bad})).is_err(), "{bad:?}");
        }
        assert!(call_for(tool("get_dashboard"), &json!({})).is_err(), "missing");
    }

    #[test]
    fn tools_need_their_scope() {
        let names = |s: Option<&[Scope]>| -> Vec<String> {
            tools_list(s)["tools"].as_array().expect("tools").iter().map(|t| t["name"].as_str().expect("name").to_string()).collect()
        };
        assert!(names(Some(&[Scope::Query])).iter().all(|n| n != "save_panel"), "a query token does not see save_panel");
        assert!(names(Some(&[Scope::Admin])).iter().any(|n| n == "save_panel"));
        assert!(names(Some(&[Scope::Ingest])).is_empty(), "an ingest token reads nothing");
        assert_eq!(names(None).len(), MCP_TOOLS.len(), "stdio (scopes unknown) lists every tool");
    }

    #[test]
    fn every_tool_schema_is_an_object() {
        for t in MCP_TOOLS {
            let v: Value = serde_json::from_str(t.input_schema).expect("tool schema is JSON");
            assert_eq!(v["type"], "object", "{}", t.name);
            if !t.body.is_empty() {
                serde_json::from_str::<Value>(t.body).expect("template is JSON");
            }
        }
    }
}
