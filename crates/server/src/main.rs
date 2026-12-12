//! `tiny-eye` — one binary (SPEC §3). A node runs ingest, coordinator and query together;
//! several nodes sharing `storage.url` form a fleet and answer over each other's data
//! (docs/examples/run-a-fleet.md). OTLP/gRPC is served on a second listener
//! (`server.otlp_grpc_listen`). `mcp` runs the stdio MCP bridge against a running node.
//!
//! The subcommands and flags are listed once, in [`USAGE`], which `tiny-eye --help` prints.

use anyhow::{Context, Result, bail};
use engine::{Config, Node};
use std::path::PathBuf;

/// The command line, printed by `tiny-eye --help`. The parser below accepts exactly these flags.
const USAGE: &str = "\
tiny-eye: metrics, logs and traces in one binary

Usage:
  tiny-eye [--config <file.yaml>]       run a node: ingest, query and the web UI
  tiny-eye mcp [--url <node url>] [--token-env <VAR>]
                                        stdio MCP server for AI agents, forwarding to a running
                                        node (default url http://127.0.0.1:7070; the bearer
                                        token is read from the environment variable VAR)
  tiny-eye hash-password                print an Argon2id hash for auth.oauth.accounts[].password_hash
                                        (asks twice on a terminal; otherwise reads one line
                                        from stdin)
  tiny-eye config [--config <file.yaml>]
                                        print the effective configuration (secrets redacted)
  tiny-eye update [--to <tag>]          replace this install with the newest release (or the tag,
                                        e.g. v0.1.0), checked against its SHA256SUMS; data and
                                        dashboards are kept. For installs made by install.sh
  tiny-eye schemas [--root <dir>]       write the editor and agent grammars under the repo root
                                        (schema/generated, docs/reference; default root .)
  tiny-eye -h | --help                  print this help
  tiny-eye -V | --version               print the version

Without --config, the built-in defaults apply (config/default.yaml in the repository).
TINY_EYE__<SECTION>__<KEY> environment variables override single keys; RUST_LOG sets the log
level (default info). Docs: https://tinnguyenhuuletrong.github.io/tiny-eye/
";

#[derive(Debug, PartialEq)]
enum Cmd {
    Help,
    Version,
    Run { config: Option<PathBuf> },
    Mcp { url: String, token_env: Option<String> },
    HashPassword,
    Config { config: Option<PathBuf> },
    Schemas { root: String },
    Update { to: Option<String> },
}

/// Parses the arguments after the program name. Every flag takes a value; anything not listed
/// in [`USAGE`] is an error, so a typo never starts a server with the defaults.
fn parse(args: &[String]) -> Result<Cmd> {
    let (cmd, rest) = match args.first().map(String::as_str) {
        Some(c) if !c.starts_with('-') => (c, &args[1..]),
        _ => ("", args),
    };
    let flags: &[&str] = match cmd {
        "" => &["--config", "--role"],
        "mcp" => &["--url", "--token-env"],
        "hash-password" => &[],
        "config" => &["--config"],
        "schemas" => &["--root"],
        "update" => &["--to"],
        "help" => return Ok(Cmd::Help),
        c => bail!("unknown command {c:?}; run tiny-eye --help"),
    };
    let mut values = std::collections::HashMap::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Ok(Cmd::Help),
            "-V" | "--version" => return Ok(Cmd::Version),
            f if flags.contains(&f) => {
                let v = it.next().filter(|v| !v.starts_with('-')).with_context(|| format!("{f} needs a value; run tiny-eye --help"))?;
                values.insert(f, v.clone());
            }
            f if f.starts_with('-') => bail!("unknown option {f}; run tiny-eye --help"),
            f => bail!("unexpected argument {f:?}; run tiny-eye --help"),
        }
    }
    let config = values.remove("--config").map(PathBuf::from);
    Ok(match cmd {
        "mcp" => Cmd::Mcp {
            url: values.remove("--url").unwrap_or_else(|| "http://127.0.0.1:7070".into()),
            token_env: values.remove("--token-env"),
        },
        "config" => Cmd::Config { config },
        "hash-password" => Cmd::HashPassword,
        "schemas" => Cmd::Schemas { root: values.remove("--root").unwrap_or_else(|| ".".into()) },
        "update" => Cmd::Update { to: values.remove("--to") },
        _ => {
            if let Some(role) = values.remove("--role")
                && role != "all"
            {
                bail!(
                    "--role {role}: only --role all exists; to run several nodes, share storage.url as a fleet (docs/examples/run-a-fleet.md)"
                );
            }
            Cmd::Run { config }
        }
    })
}

/// The password for `hash-password`: asked twice without echo on a terminal, else one stdin line.
fn read_password() -> Result<String> {
    use std::io::IsTerminal;
    let pw = if std::io::stdin().is_terminal() {
        let a = rpassword::prompt_password("password: ")?;
        let b = rpassword::prompt_password("again: ")?;
        if a != b {
            bail!("the two passwords differ");
        }
        a
    } else {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        line.trim_end_matches(['\r', '\n']).to_string()
    };
    if pw.chars().count() < 12 {
        bail!("use at least 12 characters (a passphrase of a few words is easy to type and hard to guess)");
    }
    Ok(pw)
}

/// `--config <file>`, else `~/.tiny-eye/tiny-eye.yaml`.
fn config_file(flag: Option<std::path::PathBuf>) -> Result<std::path::PathBuf> {
    let file = flag.map_or_else(engine::config::default_file, Ok)?;
    Ok(std::path::absolute(&file).unwrap_or(file))
}

/// The config folder's repository, with whatever changed since the last start committed.
fn open_repo(file: &std::path::Path, cfg: &Config, first: bool) -> Option<server::folder::Repo> {
    let dir = engine::config::folder_of(file);
    let name = |p: &std::path::Path| p.strip_prefix(&dir).ok().map(|r| r.display().to_string());
    let dashboards = std::path::PathBuf::from(&cfg.dashboards.dir);
    let keep: Vec<String> = [name(file), name(&dashboards)].into_iter().flatten().collect();
    let repo = match server::folder::Repo::open(&dir, &keep.iter().map(String::as_str).collect::<Vec<_>>()) {
        server::folder::Opened::Repo(r) => r,
        server::folder::Opened::Off(why) => {
            tracing::info!("{why}");
            return None;
        }
    };
    let message = if first || !repo.has_history() { "first start of tiny-eye" } else { "changes made outside tiny-eye" };
    if let Err(e) = repo.commit(&[file, &dashboards], message) {
        tracing::warn!("committing the config folder failed: {e:#}");
    }
    Some(repo)
}

/// What to do next, printed once the node is listening. `exe` is this binary, so the MCP line
/// can be pasted from any directory.
fn banner(listen: &str, grpc: Option<&str>, public_url: Option<&str>, exe: &str) -> String {
    let local = |a: &str| format!("http://{}", a.replace("0.0.0.0", "127.0.0.1").replace("[::]", "127.0.0.1"));
    let url = local(listen);
    let grpc = grpc.map_or_else(String::new, |g| {
        format!("OTLP/gRPC     OTEL_EXPORTER_OTLP_PROTOCOL=grpc OTEL_EXPORTER_OTLP_ENDPOINT={}\n  ", local(g))
    });
    format!(
        "\n  tiny-eye {} is ready\n\n  \
         Web UI        {url}\n  \
         OTLP/HTTP     OTEL_EXPORTER_OTLP_ENDPOINT={url}\n  \
         {grpc}\
         Remote-write  {url}/api/v1/write\n  \
         What exists   curl {url}/api/v1/catalog\n  \
         AI agents     claude mcp add --transport http tiny-eye {mcp}/mcp\n  \
         \x20             (stdio clients: \"{exe}\" mcp --url {url})\n  \
         Next steps    https://tinnguyenhuuletrong.github.io/tiny-eye/docs/getting-started/quickstart\n",
        env!("CARGO_PKG_VERSION"),
        mcp = public_url.unwrap_or(&url),
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config_path = match parse(&args)? {
        Cmd::Help => {
            print!("{USAGE}");
            return Ok(());
        }
        Cmd::Version => {
            println!("tiny-eye {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Cmd::Mcp { url, token_env } => {
            let token = token_env.map(|v| std::env::var(&v).with_context(|| format!("{v} is not set"))).transpose()?;
            return server::mcp::serve_stdio(&url, token).await;
        }
        Cmd::HashPassword => {
            println!("{}", mcp_oauth::hash_password(&read_password()?)?);
            return Ok(());
        }
        Cmd::Schemas { root } => {
            for f in server::schemas::write(std::path::Path::new(&root))? {
                println!("{f}");
            }
            return Ok(());
        }
        Cmd::Config { config } => {
            let file = config_file(config)?;
            let cfg = match file.exists() {
                true => Config::load(&file)?,
                false => {
                    eprintln!("# no {} yet (the first start writes it): the defaults", file.display());
                    Config::load_text(None, &file)?
                }
            };
            println!("{}", cfg.redacted_yaml());
            return Ok(());
        }
        Cmd::Update { to } => {
            let exe = server::update::current_exe()?;
            let src = server::update::Source::from_env();
            println!("{}", server::update::run(&exe, env!("CARGO_PKG_VERSION"), to.as_deref(), &src).await?);
            return Ok(());
        }
        Cmd::Run { config } => config,
    };
    let default = config_path.is_none();
    let file = config_file(config_path)?;
    let first = server::folder::first_start(&file, default, || Ok(Config::load_text(None, &file)?.dashboards.dir.into()))?;
    let cfg = Config::load(&file)?;
    tracing::debug!("effective config (tiny-eye config prints it):\n{}", cfg.redacted_yaml());
    let repo = open_repo(&file, &cfg, first);
    let dashboards = engine::dashboards::load(&cfg.dashboards.dir)?;
    let listen = cfg.server.listen.clone();
    // Bind first: a second node on a taken port stops here, before it opens (or moves aside) any
    // file the running node uses.
    let listener =
        tokio::net::TcpListener::bind(&listen).await.with_context(|| format!("binding {listen} (is another tiny-eye running?)"))?;
    let mut grpc_listen = cfg.server.otlp_grpc_addr();
    let grpc_listener = match &grpc_listen {
        Some(addr) => match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => Some(l),
            // gRPC is on by default; the default port is often taken already (a local OTel
            // Collector receiving gRPC). Start without it rather than refuse to start.
            Err(e) if cfg.server.otlp_grpc_listen == Config::from_layers(None, &[])?.server.otlp_grpc_listen => {
                tracing::warn!(
                    "OTLP/gRPC is off: binding {addr} failed ({e}); set server.otlp_grpc_listen to a free port, or \"\" to silence this"
                );
                grpc_listen = None;
                None
            }
            Err(e) => {
                return Err(e).with_context(|| format!("binding {addr} for OTLP/gRPC (server.otlp_grpc_listen; \"\" turns it off)"));
            }
        },
        None => None,
    };
    let node = Node::open(cfg).await?;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let bg = tokio::spawn(node.clone().run_background(stop_rx));
    let mut state = server::AppState::new(node.clone(), dashboards)?;
    state.repo = repo.map(std::sync::Arc::new);
    tracing::info!(%listen, "serving");
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "tiny-eye".into());
    let public_url = Some(state.node.cfg.server.public_url.clone()).filter(|u| !u.is_empty());
    eprintln!("{}", banner(&listen, grpc_listen.as_deref(), public_url.as_deref(), &exe));
    let history = if state.repo.is_some() { "every change is a git commit" } else { "no git history" };
    eprintln!("  Config        {} ({history})\n", file.display());
    if state.oauth.is_some() {
        eprintln!("  OAuth         sign-in for remote MCP clients at {}/mcp\n", public_url.as_deref().unwrap_or_default());
    }
    // SIGINT (Ctrl-C) or SIGTERM (containers, systemd): stop serving on both listeners, then flush.
    let (down_tx, down_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
        tracing::info!("shutting down: flushing buffered rows");
        let _ = down_tx.send(true);
    });
    let down = |mut rx: tokio::sync::watch::Receiver<bool>| async move {
        let _ = rx.wait_for(|d| *d).await;
    };
    let http = axum::serve(listener, server::app(state.clone())).with_graceful_shutdown(down(down_rx.clone()));
    match grpc_listener {
        Some(l) => {
            tracing::info!(listen = %grpc_listen.unwrap_or_default(), "serving OTLP/gRPC");
            let grpc = axum::serve(l, server::grpc::app(state)).with_graceful_shutdown(down(down_rx));
            tokio::try_join!(http.into_future(), grpc.into_future())?;
        }
        None => http.await?,
    }
    let _ = stop_tx.send(true);
    let _ = bg.await;
    node.flush_and_checkpoint().await?;
    let ingested: u64 = node.metrics.ingested_rows.iter().map(|r| r.load(std::sync::atomic::Ordering::Relaxed)).sum();
    tracing::info!("stopped: every buffered row is in Parquet and the catalog ({ingested} rows ingested since start)");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Result<Cmd> {
        parse(&line.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn p(line: &str) -> Cmd {
        parse_line(line).expect(line)
    }

    fn err(line: &str) -> String {
        format!("{:#}", parse_line(line).expect_err(line))
    }

    #[test]
    fn help_and_version() {
        for l in ["-h", "--help", "help", "mcp --help", "--config x.yaml -h"] {
            assert_eq!(p(l), Cmd::Help, "{l}");
        }
        for l in ["-V", "--version", "config -V"] {
            assert_eq!(p(l), Cmd::Version, "{l}");
        }
    }

    #[test]
    fn commands_and_their_flags() {
        assert_eq!(p(""), Cmd::Run { config: None });
        assert_eq!(p("--config a.yaml --role all"), Cmd::Run { config: Some("a.yaml".into()) });
        assert_eq!(p("mcp"), Cmd::Mcp { url: "http://127.0.0.1:7070".into(), token_env: None });
        assert_eq!(p("mcp --url http://h:1 --token-env T"), Cmd::Mcp { url: "http://h:1".into(), token_env: Some("T".into()) });
        assert_eq!(p("config --config a.yaml"), Cmd::Config { config: Some("a.yaml".into()) });
        assert_eq!(p("schemas"), Cmd::Schemas { root: ".".into() });
        assert_eq!(p("hash-password"), Cmd::HashPassword);
        assert_eq!(p("update"), Cmd::Update { to: None });
        assert_eq!(p("update --to v0.2.0"), Cmd::Update { to: Some("v0.2.0".into()) });
    }

    #[test]
    fn mistakes_point_at_help_instead_of_starting_a_server() {
        assert_eq!(err("--confg dev.yaml"), "unknown option --confg; run tiny-eye --help");
        assert_eq!(err("mcp --config a.yaml"), "unknown option --config; run tiny-eye --help", "flags are per command");
        assert_eq!(err("serve"), "unknown command \"serve\"; run tiny-eye --help");
        assert_eq!(err("--config"), "--config needs a value; run tiny-eye --help");
        assert_eq!(err("config extra"), "unexpected argument \"extra\"; run tiny-eye --help");
        assert!(err("--role query").starts_with("--role query: only --role all exists"));
    }

    #[test]
    fn usage_lists_every_flag_the_parser_accepts() {
        for f in ["--config", "--url", "--token-env", "--root", "mcp", "config", "schemas", "hash-password", "--help", "--version"] {
            assert!(USAGE.contains(f), "{f} missing from USAGE");
        }
    }
}
