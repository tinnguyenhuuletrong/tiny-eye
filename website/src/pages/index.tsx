import Link from "@docusaurus/Link";
import useBaseUrl from "@docusaurus/useBaseUrl";
import useDocusaurusContext from "@docusaurus/useDocusaurusContext";
import Layout from "@theme/Layout";
import { type ReactNode, useState } from "react";
import styles from "./index.module.css";

// Every claim on this page is backed by the docs it links to; numbers come from docs/deep-dive/evidence.
const QUICKSTART = "/docs/getting-started/quickstart";
const MCP_GUIDE = "/docs/examples/ai-agents-mcp";
const MCP_ADD = "claude mcp add --transport http tiny-eye http://127.0.0.1:7070/mcp";
const INSTALL = "curl -fsSL https://raw.githubusercontent.com/tinnguyenhuuletrong/tiny-eye/main/install.sh | sh";

const WHY = "/docs/getting-started/why-tiny-eye";
// "What makes it different": built items only, plus planned ones labelled as such (see the docs page).
const DIFFERENT: { title: string; text: string; anchor: string; planned?: boolean }[] = [
  {
    title: "Charts in Claude and ChatGPT",
    text: "Add it as a connector, sign in once, and the answers come back as charts, waterfalls and dashboards.",
    anchor: "ask-claude-or-chatgpt-get-a-chart",
  },
  {
    title: "Files that outlive the engine",
    text: "Plain Parquet and a DuckLake catalog in your bucket. Any Parquet reader opens them.",
    anchor: "your-telemetry-is-open-parquet-you-own",
  },
  {
    title: "Queryable once acknowledged",
    text: "A row can be queried the moment the node accepts it, before it is written to a file. Each row is counted once.",
    anchor: "acknowledged-means-queryable",
  },
  {
    title: "Rate panels in one pass",
    text: "A 6 h rate panel over 2,000 series: 3.7 s → 0.58 s, by reading each file once.",
    anchor: "panel-cost-grows-with-series-and-steps-not-window-size",
  },
  {
    title: "Maintenance scoped to new data",
    text: "Background work touches only new data: merging files rewrites only the hours that changed.",
    anchor: "maintenance-only-rewrites-what-changed",
  },
  {
    title: "Materialized panels",
    text: "Mark a panel materialize: true; long-range reads use stored points, up to 12× faster on aggregations, same answer.",
    anchor: "materialized-panels-maintained-incrementally",
  },
  {
    title: "A fleet without a coordinator",
    text: "Several nodes share one bucket and answer over each other's data, about 2 minutes behind. Nothing else to run.",
    anchor: "nodes-share-a-bucket-not-a-coordinator",
  },
];

const PROOF = [
  { title: "Prometheus-exact", text: "105/105 conformance cases", to: "/docs/deep-dive/evidence/tqs-coverage" },
  { title: "Parquet you own", text: "on local disk or S3", to: "/docs/deep-dive/storage-format" },
  { title: "One binary", text: "UI, API, MCP built in", to: "/docs/deep-dive/architecture" },
  { title: "Charts in the chat", text: "Claude and ChatGPT draw the answers", to: MCP_GUIDE },
];

function CopyButton({ text }: { text: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () =>
    navigator.clipboard.writeText(text).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  return (
    <button type="button" className={styles.copy} onClick={copy} aria-label="Copy to clipboard">
      {copied ? "Copied" : "Copy"}
    </button>
  );
}

function Feature(props: { eyebrow: string; title: string; to: string; link: string; children: ReactNode; media: ReactNode; flip?: boolean }) {
  return (
    <section className={`${styles.feature} ${props.flip ? styles.flip : ""}`}>
      <div className={styles.featureText}>
        <p className={styles.eyebrow}>{props.eyebrow}</p>
        <h2>{props.title}</h2>
        <p>{props.children}</p>
        <Link to={props.to}>{props.link} →</Link>
      </div>
      <div className={styles.featureMedia}>{props.media}</div>
    </section>
  );
}

export default function Home(): ReactNode {
  const { organizationName, projectName, tagline } = useDocusaurusContext().siteConfig;
  const repoUrl = `https://github.com/${organizationName}/${projectName}`;
  const tryIt = `${INSTALL} && ~/.tiny-eye/tiny-eye`;
  return (
    <Layout title="Observability in one binary" description={tagline}>
      <main className={styles.page}>
        <header className={styles.hero}>
          <div className={styles.heroText}>
            <h1>Metrics, logs and traces in one binary, stored as Parquet you own.</h1>
            <p className={styles.lead}>
              tiny-eye ingests Prometheus remote-write, OTLP and Loki push, writes sorted ZSTD Parquet to disk or S3, and answers
              queries whose metric results match Prometheus point for point. Ask Claude or ChatGPT, and they draw the answers in the chat.
            </p>
            <div className={styles.buttons}>
              <Link className="button button--primary button--lg" to={QUICKSTART}>
                Get started
              </Link>
              <Link className="button button--secondary button--outline button--lg" to={MCP_GUIDE}>
                Connect an AI agent
              </Link>
            </div>
          </div>
          <video
            className={`screenshot ${styles.heroMedia}`}
            src={useBaseUrl("/how-it-works.mp4")}
            poster={useBaseUrl("/how-it-works.png")}
            autoPlay
            muted
            loop
            playsInline
            aria-label="How tiny-eye works: ingest, Parquet, DuckLake, TQS"
          />
        </header>

        <ul className={styles.proof}>
          {PROOF.map((p) => (
            <li key={p.title}>
              <Link to={p.to}>
                <strong>{p.title}</strong>
                <span>{p.text}</span>
              </Link>
            </li>
          ))}
        </ul>

        <section className={styles.different}>
          <div className={styles.differentHead}>
            <h2>What makes it different</h2>
            <Link to={WHY}>Read the details and the evidence →</Link>
          </div>
          <ul>
            {DIFFERENT.map((d) => (
              <li key={d.title}>
                <Link to={`${WHY}#${d.anchor}`}>
                  <strong>
                    {d.title}
                    {d.planned && <span className={styles.planned}>Planned</span>}
                  </strong>
                  <span>{d.text}</span>
                </Link>
              </li>
            ))}
          </ul>
        </section>

        <Feature
          eyebrow="Dashboards"
          title="Dashboards that live in git"
          to="/docs/examples/dashboards-as-code"
          link="Build dashboards as code"
          media={<img className="screenshot" src={useBaseUrl("/ui-dashboard.jpg")} alt="The Shop overview dashboard" loading="lazy" />}
        >
          Each dashboard is a YAML file of TQS panels. Drag and resize panels in the web UI and the layout is saved back to the file,
          as a git commit in the folder that also holds the config.
        </Feature>

        <Feature
          flip
          eyebrow="Materialized panels"
          title="Do the work once, keep the answer"
          to="/docs/deep-dive/materialized-panels"
          link="How materialized panels work"
          media={
            <video
              className="screenshot"
              src={useBaseUrl("/materialized-panels.mp4")}
              poster={useBaseUrl("/materialized-panels.png")}
              autoPlay
              muted
              loop
              playsInline
              aria-label="Materialized panels: stored points, a refresh that computes only the newest steps, and recompute after late data"
            />
          }
        >
          Mark a panel <code>materialize: true</code>. A background task stores each finished step, a refresh reads them and computes
          only the newest part, and late data is recomputed. The answer equals the raw query; aggregations over many series on long ranges are up to 12× faster once the range is stored.
        </Feature>

        <Feature
          eyebrow="Explore and traces"
          title="From a spike to the span"
          to="/docs/examples/query-cookbook"
          link="Browse the query cookbook"
          media={<img className="screenshot" src={useBaseUrl("/ui-explore.jpg")} alt="Explore with the Builder and TQS switch" loading="lazy" />}
        >
          Build a query with the Builder or write TQS directly, open any trace as a waterfall, and group log lines into patterns.
        </Feature>

        <Feature
          flip
          eyebrow="AI agents (MCP)"
          title="Ask Claude or ChatGPT, get a chart"
          to={MCP_GUIDE}
          link="Connect an AI agent"
          media={
            <video
              className="screenshot"
              src={useBaseUrl("/claude-connector.mp4")}
              poster={useBaseUrl("/claude-connector.png")}
              autoPlay
              muted
              loop
              playsInline
              aria-label="Claude.ai with the tiny-eye connector: a dashboard, a chart of requests by route, a trace waterfall and error logs drawn in the chat"
            />
          }
        >
          tiny-eye is an MCP server. Agents find your metrics, write and check queries, and read traces and logs; in Claude and ChatGPT
          the answers come back as charts, tables, waterfalls and whole dashboards (setup: an HTTPS tunnel and a password). For text
          answers in Claude Code on your machine, one command: <code>{MCP_ADD}</code>
        </Feature>

        <section className={styles.cta}>
          <div>
            <h2>Run it on your laptop</h2>
            <p>
              Linux or macOS (Apple silicon), nothing else to install. The web UI is then on http://127.0.0.1:7070, with config,
              dashboards and data in ~/.tiny-eye; the quickstart sends it data.
            </p>
          </div>
          <div className={styles.ctaCode}>
            <code>{tryIt}</code>
            <CopyButton text={tryIt} />
          </div>
          <nav className={styles.ctaLinks}>
            <Link to="/docs">Docs</Link>
            <Link href={repoUrl}>GitHub</Link>
            <Link to="/docs/category/guides">Examples</Link>
          </nav>
        </section>
      </main>
    </Layout>
  );
}
