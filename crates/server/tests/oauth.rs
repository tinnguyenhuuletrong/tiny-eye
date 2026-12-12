//! OAuth 2.1 sign-in for remote MCP clients, as a Claude or ChatGPT connector goes through it,
//! against a running node: discovery from the 401, client registration, the login page, PKCE,
//! the code exchange, /mcp with the token (tools by the account's scopes), refresh rotation with
//! reuse detection, revocation, and what is stored on disk.

#![allow(clippy::unwrap_used)]

use base64::Engine;
use engine::{Config, Node};
use serde_json::{Value, json};
use sha2::Digest;
use std::collections::HashMap;

const CALLBACK: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk-and-some-more-entropy";

struct Node1 {
    url: String,
    store: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

async fn start() -> Node1 {
    start_with(None, &mcp_oauth::hash_password("reader passphrase").unwrap()).await
}

/// A node with its own data, the OAuth store at `store` (default: in its own directory), and
/// this password hash for `reader`.
async fn start_with(store: Option<&std::path::Path>, reader: &str) -> Node1 {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let d = dir.path().display();
    let store = store.map_or_else(|| dir.path().join("oauth.json"), std::path::Path::to_path_buf);
    let admin = mcp_oauth::hash_password("admin passphrase").unwrap();
    let yaml = format!(
        "duckdb: {{ extension_dir: {} }}\nstorage: {{ url: {d}/o }}\ncatalog: {{ url: {d}/c.ducklake }}\ningest: {{ wal_dir: {d}/w }}\n\
         fleet: {{ dir: {d}/fleet }}\nmaterialize: {{ path: {d}/mat.duckdb }}\ndashboards: {{ dir: {d}/dash }}\n\
         server: {{ public_url: \"{url}\" }}\n\
         auth:\n  oauth:\n    store: {}\n    refresh_token_ttl: 30m\n    accounts:\n\
         \x20     - {{ name: reader, password_hash: \"{reader}\", scopes: [query] }}\n\
         \x20     - {{ name: boss, password_hash: \"{admin}\", scopes: [admin] }}\n",
        root.join(".tools/duckdb_ext").display(),
        store.display(),
    );
    let cfg = Config::from_layers(Some(&yaml), &[]).unwrap();
    let node = Node::open(cfg).await.unwrap();
    let state = server::AppState::new(node, vec![]).unwrap();
    tokio::spawn(async move { axum::serve(listener, server::app(state)).await.unwrap() });
    Node1 { url, store, _dir: dir }
}

/// A client that shows every status and never follows redirects (the test reads `Location`).
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).max_redirects(0).build().into()
}

struct Resp {
    status: u16,
    headers: HashMap<String, String>,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
    fn header(&self, k: &str) -> &str {
        self.headers.get(k).map(String::as_str).unwrap_or_default()
    }
}

fn read(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Resp {
    let mut r = r.unwrap();
    let headers = r.headers().iter().map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or_default().to_string())).collect();
    Resp { status: r.status().as_u16(), headers, body: r.body_mut().read_to_string().unwrap() }
}

fn get(url: &str) -> Resp {
    read(agent().get(url).call())
}

fn form(url: &str, fields: &[(&str, &str)]) -> Resp {
    read(agent().post(url).send_form(fields.iter().copied()))
}

fn mcp(url: &str, token: &str, method: &str) -> Resp {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {}});
    read(
        agent()
            .post(&format!("{url}/mcp"))
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(msg.to_string()),
    )
}

fn challenge() -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(VERIFIER.as_bytes()))
}

fn register(url: &str, name: &str) -> String {
    let r = read(agent().post(&format!("{url}/oauth/register")).send_json(json!({"client_name": name, "redirect_uris": [CALLBACK]})));
    assert_eq!(r.status, 201, "{}", r.body);
    r.json()["client_id"].as_str().unwrap().to_string()
}

fn authorize_url(url: &str, client: &str, redirect: &str) -> String {
    let q: String = form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", client)
        .append_pair("redirect_uri", redirect)
        .append_pair("code_challenge", &challenge())
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", "xyz")
        .append_pair("resource", &format!("{url}/mcp"))
        .finish();
    format!("{url}/oauth/authorize?{q}")
}

/// The login id from the consent page's form.
fn login_id(page: &str) -> String {
    let at = page.find("name=login value=\"").unwrap() + "name=login value=\"".len();
    page[at..].split('"').next().unwrap().to_string()
}

/// Signs in on the login page; the query of the redirect back to the client.
fn sign_in(url: &str, client: &str, user: &str, password: &str) -> HashMap<String, String> {
    let page = get(&authorize_url(url, client, CALLBACK));
    assert_eq!(page.status, 200, "{}", page.body);
    let r = form(
        &format!("{url}/oauth/authorize"),
        &[("login", &login_id(&page.body)), ("username", user), ("password", password), ("action", "allow")],
    );
    assert!((300..400).contains(&r.status), "{} {}", r.status, r.body);
    let loc = r.header("location");
    assert!(loc.starts_with(&format!("{CALLBACK}?")), "{loc}");
    form_urlencoded::parse(loc.split_once('?').unwrap().1.as_bytes()).into_owned().collect()
}

fn exchange(url: &str, client: &str, code: &str, verifier: &str) -> Resp {
    form(
        &format!("{url}/oauth/token"),
        &[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", code),
            ("redirect_uri", CALLBACK),
            ("code_verifier", verifier),
        ],
    )
}

fn refresh(url: &str, client: &str, token: &str) -> Resp {
    form(&format!("{url}/oauth/token"), &[("grant_type", "refresh_token"), ("client_id", client), ("refresh_token", token)])
}

fn tools(url: &str, token: &str) -> Vec<String> {
    let r = mcp(url, token, "tools/list");
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connector_signs_in_and_uses_mcp() {
    let n = start().await;
    let url = n.url.clone();
    tokio::task::spawn_blocking(move || flow(&url)).await.unwrap();

    // Clients and refresh tokens survive a restart; the file holds no token, only hashes.
    let saved = std::fs::read_to_string(&n.store).unwrap();
    let v: Value = serde_json::from_str(&saved).unwrap();
    assert!(!v["clients"].as_object().unwrap().is_empty() && !v["refresh"].as_object().unwrap().is_empty(), "{saved}");
    assert!(!saved.contains("passphrase") && !saved.contains("$argon2"), "no secrets in the store");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&n.store).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_password_signs_out_the_old_sign_ins() {
    let hash = mcp_oauth::hash_password("reader passphrase").unwrap();
    let first = start_with(None, &hash).await;
    let url = first.url.clone();
    let (client, refresh1) = tokio::task::spawn_blocking(move || {
        let client = register(&url, "Test Agent");
        let q = sign_in(&url, &client, "reader", "reader passphrase");
        let t = exchange(&url, &client, &q["code"], VERIFIER).json();
        (client, t["refresh_token"].as_str().unwrap().to_string())
    })
    .await
    .unwrap();
    // A restart with the same hash keeps the sign-in.
    let same = start_with(Some(&first.store), &hash).await;
    let url = same.url.clone();
    let (c, r) = (client.clone(), refresh1.clone());
    let refresh2 = tokio::task::spawn_blocking(move || {
        let r = refresh(&url, &c, &r);
        assert_eq!(r.status, 200, "same password: still signed in: {}", r.body);
        r.json()["refresh_token"].as_str().unwrap().to_string()
    })
    .await
    .unwrap();
    // A restart with a new password ends it.
    let changed = start_with(Some(&first.store), &mcp_oauth::hash_password("a new passphrase").unwrap()).await;
    let url = changed.url.clone();
    tokio::task::spawn_blocking(move || {
        let r = refresh(&url, &client, &refresh2);
        assert_eq!(
            (r.status, r.json()["error_description"].as_str()),
            (400, Some("the account's password changed; sign in again")),
            "{}",
            r.body
        );
    })
    .await
    .unwrap();
}

fn flow(url: &str) {
    // 1. Discovery: the 401 on /mcp points at the protected-resource metadata.
    let r = read(agent().post(&format!("{url}/mcp")).header("Content-Type", "application/json").send("{}"));
    assert_eq!(r.status, 401);
    let wa = r.header("www-authenticate");
    assert_eq!(wa, format!("Bearer resource_metadata=\"{url}/.well-known/oauth-protected-resource/mcp\""));
    let prm = get(&format!("{url}/.well-known/oauth-protected-resource/mcp")).json();
    assert_eq!(prm["resource"], format!("{url}/mcp"));
    assert_eq!(prm["authorization_servers"], json!([url]));
    let asm = get(&format!("{url}/.well-known/oauth-authorization-server")).json();
    assert_eq!(asm["issuer"], url);
    assert_eq!(asm["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(asm["token_endpoint"], format!("{url}/oauth/token"));
    assert_eq!(get(&format!("{url}/.well-known/oauth-authorization-server")).header("access-control-allow-origin"), "*");
    assert_eq!(asm["client_id_metadata_document_supported"], true);
    // A discovery document this node does not serve is a 404, not the web UI's page (clients
    // probing for OpenID Connect must not get HTML).
    let oidc = get(&format!("{url}/.well-known/openid-configuration"));
    assert_eq!(oidc.status, 404, "{}", oidc.body);

    // 2. Registration: public clients, safe redirect URIs only.
    let bad = read(agent().post(&format!("{url}/oauth/register")).send_json(json!({"redirect_uris": ["http://evil.example/cb"]})));
    assert_eq!((bad.status, bad.json()["error"].as_str()), (400, Some("invalid_redirect_uri")));
    let huge = json!({"client_name": "x".repeat(5000), "redirect_uris": [CALLBACK]});
    let big = read(agent().post(&format!("{url}/oauth/register")).send_json(huge));
    assert_eq!((big.status, big.json()["error"].as_str()), (400, Some("invalid_client_metadata")), "anyone may register: a size cap");
    let client = register(url, "Claude <script>alert(1)</script>");

    // 3. The login page: names the client (escaped), cannot be framed; a foreign redirect URI
    // is refused on the page, never redirected to.
    let page = get(&authorize_url(url, &client, CALLBACK));
    assert_eq!(page.status, 200);
    assert!(page.body.contains("Claude &lt;script&gt;") && !page.body.contains("<script>"), "{}", page.body);
    assert!(page.body.contains("registered itself here; nothing confirms its name"), "a self-registered name is marked as such");
    assert_eq!(page.header("x-frame-options"), "DENY");
    assert!(page.header("content-security-policy").contains("frame-ancestors 'none'"));
    let foreign = get(&authorize_url(url, &client, "https://evil.example/cb"));
    assert_eq!(foreign.status, 400);
    assert!(foreign.header("location").is_empty());
    let unknown = get(&authorize_url(url, "no-such-client", CALLBACK));
    assert_eq!(unknown.status, 400);

    // A wrong password shows the page again; the right one sends a code with state and iss.
    let login = login_id(&page.body);
    let wrong =
        form(&format!("{url}/oauth/authorize"), &[("login", &login), ("username", "reader"), ("password", "guess"), ("action", "allow")]);
    assert_eq!(wrong.status, 200);
    assert!(wrong.body.contains("Wrong account or password."));
    let q = sign_in(url, &client, "reader", "reader passphrase");
    assert_eq!((q["state"].as_str(), q["iss"].as_str()), ("xyz", url));

    // Deny goes back to the client as access_denied.
    let page = get(&authorize_url(url, &client, CALLBACK));
    let deny = form(&format!("{url}/oauth/authorize"), &[("login", &login_id(&page.body)), ("action", "deny")]);
    assert!(
        deny.header("location").contains("error=access_denied") && deny.header("location").contains("state=xyz"),
        "{}",
        deny.header("location")
    );

    // 4. The code: PKCE must match, and it works once.
    let wrong_verifier = exchange(url, &client, &q["code"], &"x".repeat(50));
    assert_eq!(wrong_verifier.json()["error"], "invalid_grant");
    let q = sign_in(url, &client, "reader", "reader passphrase");
    let t = exchange(url, &client, &q["code"], VERIFIER);
    assert_eq!(t.status, 200, "{}", t.body);
    assert_eq!(t.header("cache-control"), "no-store");
    let t = t.json();
    assert_eq!((t["token_type"].as_str(), t["scope"].as_str()), (Some("Bearer"), Some("query")));
    let secs = t["expires_in"].as_u64().unwrap();
    assert!((1790..=1800).contains(&secs), "an access token never outlives its sign-in (30m here): {secs}");
    assert_eq!(exchange(url, &client, &q["code"], VERIFIER).json()["error"], "invalid_grant", "a code is single-use");
    let (access, refresh1) = (t["access_token"].as_str().unwrap().to_string(), t["refresh_token"].as_str().unwrap().to_string());

    // 5. The token on /mcp: tools follow the account's scopes.
    assert_eq!(mcp(url, &access, "initialize").status, 200);
    let names = tools(url, &access);
    assert!(names.contains(&"run_tqs".to_string()) && !names.contains(&"save_panel".to_string()), "{names:?}");
    let ingest = read(agent().post(&format!("{url}/v1/logs")).header("Authorization", &format!("Bearer {access}")).send(""));
    assert_eq!(ingest.status, 403, "an MCP sign-in cannot ingest");
    let boss = register(url, "ChatGPT");
    let bq = sign_in(url, &boss, "boss", "admin passphrase");
    let bt = exchange(url, &boss, &bq["code"], VERIFIER).json();
    assert!(tools(url, bt["access_token"].as_str().unwrap()).contains(&"save_panel".to_string()));
    let admin_ingest = read(
        agent()
            .post(&format!("{url}/v1/logs"))
            .header("Authorization", &format!("Bearer {}", bt["access_token"].as_str().unwrap()))
            .send(""),
    );
    assert_eq!(admin_ingest.status, 403, "not even an admin sign-in ingests");

    // A password never comes in a URL: the callback is for providers that redirect.
    let page = get(&authorize_url(url, &client, CALLBACK));
    let cb = get(&format!("{url}/oauth/callback?state={}&username=reader&password=reader%20passphrase", login_id(&page.body)));
    assert_eq!(cb.status, 400);
    assert!(cb.header("location").is_empty());

    // 6. Refresh rotates, without extending the sign-in; presenting a rotated-out token again
    // ends the whole grant.
    let r2 = refresh(url, &client, &refresh1);
    assert_eq!(r2.status, 200, "{}", r2.body);
    let r2 = r2.json();
    let (access2, refresh2) = (r2["access_token"].as_str().unwrap().to_string(), r2["refresh_token"].as_str().unwrap().to_string());
    assert_ne!(refresh1, refresh2);
    assert!(r2["expires_in"].as_u64().unwrap() <= secs, "refreshing does not extend the sign-in");
    assert_eq!(mcp(url, &access2, "initialize").status, 200);
    assert_eq!(refresh(url, &boss, &refresh2).json()["error"], "invalid_grant", "bound to its client");
    assert_eq!(refresh(url, &client, &refresh1).json()["error"], "invalid_grant", "reuse is refused");
    assert_eq!(refresh(url, &client, &refresh2).json()["error"], "invalid_grant", "and revokes the family");
    assert_eq!(mcp(url, &access2, "initialize").status, 401);
    assert_eq!(mcp(url, &access, "initialize").status, 401);

    // 7. Revocation (RFC 7009): a refresh token ends its grant.
    let br = bt["refresh_token"].as_str().unwrap();
    assert_eq!(form(&format!("{url}/oauth/revoke"), &[("token", br)]).status, 200);
    assert_eq!(mcp(url, bt["access_token"].as_str().unwrap(), "initialize").status, 401);
    assert_eq!(form(&format!("{url}/oauth/revoke"), &[("token", "never-issued")]).status, 200);

    // A live grant stays in the store for the restart check.
    let q = sign_in(url, &client, "reader", "reader passphrase");
    assert_eq!(exchange(url, &client, &q["code"], VERIFIER).status, 200);
}
