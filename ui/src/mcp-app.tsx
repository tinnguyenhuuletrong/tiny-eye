// The MCP App view: how tiny-eye's tool results look inside Claude, ChatGPT and other hosts
// that support MCP Apps (https://github.com/modelcontextprotocol/ext-apps). The host loads this
// one page in a sandboxed iframe for the tools that declare it (`x-mcp-app` in openapi.yaml) and
// sends it the tool's result. It draws with the web UI's own panels and dashboard grid.
//
// The page has no network access of its own: when it needs more data (a dashboard's panels, a
// trace from a log line) it asks the host to call a tiny-eye tool for it (`tools/call`), if the
// host allows that. The protocol is JSON-RPC 2.0 over postMessage; this file speaks the small
// part of it the view needs (the official SDK pulls in far more than this page uses).
import "uplot/dist/uPlot.min.css";
import "./styles.css";
import "./mcp-app.css";
import { render } from "preact";
import { useEffect, useState } from "preact/hooks";
import { ApiError, setTransport, type Dashboard, type Problem, type QueryResponse, type Tqs } from "./api";
import { Board } from "./board";
import { PanelBody } from "./panels";
import { RANGES, type Range } from "./tqs";
import { Empty, Seg, ToastHost } from "./ui";

/** The MCP Apps protocol version this view speaks (ext-apps `LATEST_PROTOCOL_VERSION`). */
const PROTOCOL = "2026-01-26";

type Json = Record<string, unknown>;
interface ToolResult { content?: { type: string; text?: string }[]; structuredContent?: Json; isError?: boolean; _meta?: Json }
interface HostContext { theme?: "light" | "dark"; toolInfo?: { tool?: { name?: string } } }

// ---- the host bridge -------------------------------------------------------------------------

const pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();
const handlers = new Map<string, (params: Json) => void>();
let nextId = 1;

function post(msg: Json) {
  window.parent.postMessage({ jsonrpc: "2.0", ...msg }, "*");
}

function request<T>(method: string, params: Json): Promise<T> {
  const id = nextId++;
  post({ id, method, params });
  return new Promise<T>((resolve, reject) => pending.set(id, { resolve: v => resolve(v as T), reject }));
}

window.addEventListener("message", e => {
  if (e.source !== window.parent) return; // only the host speaks to us
  const m = e.data as Json;
  if (!m || m.jsonrpc !== "2.0") return;
  const id = m.id as number | undefined;
  if (typeof m.method !== "string") {
    // A response to one of our requests.
    const p = id !== undefined ? pending.get(id) : undefined;
    if (!p) return;
    pending.delete(id!);
    const err = m.error as { message?: string } | undefined;
    if (err) p.reject(new Error(err.message ?? "the host refused the request"));
    else p.resolve(m.result);
  } else if (id !== undefined) {
    // A request from the host: ui/resource-teardown and ping just need an answer.
    if (m.method === "ui/resource-teardown" || m.method === "ping") post({ id, result: {} });
    else post({ id, error: { code: -32601, message: `${m.method} is not supported` } });
  } else {
    handlers.get(m.method)?.((m.params ?? {}) as Json);
  }
});

function applyTheme(theme?: string) {
  if (theme === "light" || theme === "dark") document.documentElement.dataset.theme = theme;
}

/** Tell the host how tall the view is, whenever that changes. */
function reportSize() {
  let last = 0;
  new ResizeObserver(() => {
    const height = Math.ceil(document.documentElement.getBoundingClientRect().height);
    if (height !== last) {
      last = height;
      post({ method: "ui/notifications/size-changed", params: { height } });
    }
  }).observe(document.documentElement);
}

/** The JSON inside a tool's `<data status="…">…</data>` text block, and its status. */
function dataBlock(r: ToolResult): { status: number; body: unknown } {
  const text = r.content?.find(c => c.type === "text")?.text ?? "";
  const m = text.match(/^<data status="(\d+)">\n([\s\S]*)\n<\/data>$/);
  if (!m) return { status: r.isError ? 500 : 200, body: text };
  const raw = m[2].replace(/<\\\/data/g, "</data");
  try { return { status: +m[1], body: JSON.parse(raw) }; } catch { return { status: +m[1], body: raw }; }
}

/** The web UI's API calls, made as tool calls through the host. */
function viaHost(): void {
  setTransport(async (method, path, body) => {
    let name: string, args: Json;
    const doc = typeof body === "string" ? (JSON.parse(body) as Json) : (body as Json);
    if (method === "POST" && path === "/api/v1/query") [name, args] = ["run_tqs", doc];
    else if (method === "GET" && path === "/api/v1/dashboards") [name, args] = ["list_dashboards", {}];
    else if (method === "GET" && path.startsWith("/api/v1/dashboards/")) [name, args] = ["get_dashboard", { id: decodeURIComponent(path.slice(19)) }];
    else if (method === "GET" && path === "/api/v1/catalog") [name, args] = ["discover_telemetry_catalog", {}];
    else throw new ApiError(400, [], "not available in this view; ask in the chat");
    const r = await request<ToolResult>("tools/call", { name, arguments: args });
    if (r.isError) {
      const { status, body } = dataBlock(r);
      const problems = ((body as { problems?: Problem[] })?.problems ?? []) as Problem[];
      throw new ApiError(status, problems, problems.length ? problems.map(p => `${p.code} at ${p.path}: ${p.message}`).join("; ") : String(body));
    }
    return unwrap(r.structuredContent) ?? dataBlock(r).body;
  });
}

/** tiny-eye wraps a non-object answer (a list) as `{ "value": … }`, since structuredContent is an object. */
function unwrap(sc?: Json): unknown {
  if (sc && Object.keys(sc).length === 1 && "value" in sc) return sc.value;
  return sc;
}

// ---- the views -------------------------------------------------------------------------------

function DashboardView({ dash, live }: { dash: Dashboard; live: boolean }) {
  const [range, setRange] = useState<Range>("1h");
  const [tick, setTick] = useState(0);
  if (!live) {
    // The host does not let the view call tools: list what the dashboard holds.
    return (
      <div class="app-view">
        <h1 class="app-title">{dash.title}</h1>
        <Empty>{dash.panels.length} panels. This app cannot run their queries here; ask to run one in the chat.</Empty>
        <ul>{dash.panels.map(p => <li>{p.query.title ?? p.query.id}</li>)}</ul>
      </div>
    );
  }
  return (
    <div class="app-view">
      <div class="app-head">
        <h1 class="app-title">{dash.title}</h1>
        <span class="spacer" />
        <Seg label="Time range" value={range} options={RANGES.map(r => [r, r] as [Range, string])} onChange={setRange} />
        <button class="btn" type="button" onClick={() => setTick(t => t + 1)}>Refresh</button>
      </div>
      <Board dash={dash} editing={false} onChange={() => {}} vars={dash.vars ?? {}} range={range} tick={tick} onAdd={() => {}} />
    </div>
  );
}

function QueryView({ doc, d }: { doc: Tqs; d: QueryResponse }) {
  const title = (doc as { title?: string }).title ?? doc.id;
  return (
    <div class="app-view">
      <div class="app-head"><h1 class="app-title">{title}</h1><span class="app-kind">{doc.kind}</span></div>
      <div class="panel app-panel"><PanelBody panel={{ query: doc, ui: {} } as never} q={doc} d={d} sync="app" /></div>
    </div>
  );
}

function App() {
  const [ready, setReady] = useState(false);
  const [live, setLive] = useState(false);
  const [input, setInput] = useState<Json | null>(null);
  const [result, setResult] = useState<ToolResult | null>(null);
  const [failed, setFailed] = useState<string | null>(null);

  useEffect(() => {
    handlers.set("ui/notifications/tool-input", p => setInput((p.arguments ?? {}) as Json));
    handlers.set("ui/notifications/tool-result", p => setResult(p as ToolResult));
    handlers.set("ui/notifications/host-context-changed", p => applyTheme((p as HostContext).theme));
    handlers.set("ui/notifications/tool-cancelled", () => setFailed("The tool call was cancelled."));
    request<{ hostContext?: HostContext; hostCapabilities?: Json }>("ui/initialize", {
      appInfo: { name: "tiny-eye", version: "1" },
      appCapabilities: {},
      protocolVersion: PROTOCOL,
    })
      .then(init => {
        applyTheme(init.hostContext?.theme);
        if (init.hostCapabilities?.serverTools) { viaHost(); setLive(true); }
        post({ method: "ui/notifications/initialized", params: {} });
        setReady(true);
        reportSize();
      })
      .catch(e => setFailed(`The host did not start this view: ${e instanceof Error ? e.message : e}`));
  }, []);

  if (failed) return <div class="app-view"><Empty>{failed}</Empty></div>;
  if (!ready || !result) return <div class="app-view"><Empty>Waiting for the result…</Empty></div>;
  if (result.isError) return <div class="app-view"><Empty>The query failed; the details are in the chat.</Empty></div>;
  const sc = unwrap(result.structuredContent) as Json | undefined;
  if (sc && Array.isArray(sc.panels)) return <DashboardView dash={sc as unknown as Dashboard} live={live} />;
  if (sc && Array.isArray(sc.series) && Array.isArray(sc.rows)) {
    const doc = (result._meta?.["tiny-eye/query"] ?? input) as Tqs | null;
    if (doc) return <QueryView doc={doc} d={sc as unknown as QueryResponse} />;
  }
  return <div class="app-view"><Empty>Nothing to draw for this result.</Empty></div>;
}

render(<><App /><ToastHost /></>, document.getElementById("app")!);
