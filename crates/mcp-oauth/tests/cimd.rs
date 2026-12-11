//! Client ID metadata documents end to end: a client whose client_id is the URL of its document
//! signs in without registering, and documents that break the rules are refused on the page.

#![allow(clippy::unwrap_used)]

use axum::Router;
use axum::http::header;
use axum::routing::get;
use base64::Engine;
use sha2::Digest;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const VERIFIER: &str = "a-pkce-verifier-that-is-long-enough-to-be-valid-0123456789";

/// The client's side: its metadata documents (good and broken), counting fetches.
async fn client_host(fetches: Arc<AtomicUsize>) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let doc = |id: &str| {
        serde_json::json!({"client_id": format!("{base}{id}"), "client_name": "Test App", "redirect_uris": ["http://127.0.0.1/cb"],
            "token_endpoint_auth_method": "none"})
        .to_string()
    };
    let (good, mismatch) = (doc("/client.json"), doc("/other.json"));
    let n = fetches.clone();
    let app = Router::new()
        .route(
            "/client.json",
            get(move || {
                n.fetch_add(1, Ordering::SeqCst);
                let good = good.clone();
                async move { ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "max-age=600")], good) }
            }),
        )
        .route("/mismatch.json", get(move || async move { ([(header::CONTENT_TYPE, "application/json")], mismatch) }))
        .route("/moved.json", get(|| async { axum::response::Redirect::temporary("/client.json") }))
        .route(
            "/big.json",
            get(|| async { ([(header::CONTENT_TYPE, "application/json")], format!("{{\"pad\":\"{}\"}}", "x".repeat(6000))) }),
        )
        .route("/page.json", get(|| async { axum::response::Html("<html></html>") }));
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    base
}

async fn oauth(loopback: bool) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", l.local_addr().unwrap());
    let accounts = mcp_oauth::Accounts::new(vec![mcp_oauth::Account {
        name: "me".into(),
        password_hash: mcp_oauth::hash_password("a long passphrase").unwrap(),
        scopes: vec!["query".into()],
    }])
    .unwrap();
    let settings = mcp_oauth::Settings {
        issuer: issuer.clone(),
        resource_path: "/mcp".into(),
        scopes: vec!["query".into()],
        access_ttl: std::time::Duration::from_secs(3600),
        refresh_ttl: std::time::Duration::from_secs(86400),
        store: None,
        service_name: "test".into(),
        test_loopback_client_documents: loopback,
    };
    let server = mcp_oauth::OAuth::new(settings, accounts).unwrap();
    let app = server.router().route(
        "/check",
        get(move |h: axum::http::HeaderMap| {
            let server = server.clone();
            async move {
                let t = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
                server.verify(t).map(|p| p.subject).unwrap_or_default()
            }
        }),
    );
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    issuer
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).max_redirects(0).build().into()
}

/// GET /oauth/authorize for `client_id` returning to a loopback port the document did not list.
fn authorize(issuer: &str, client_id: &str) -> (u16, String) {
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(VERIFIER.as_bytes()));
    let q: String = form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", "http://127.0.0.1:5555/cb")
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .finish();
    let mut r = agent().get(&format!("{issuer}/oauth/authorize?{q}")).call().unwrap();
    (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_signs_in_with_its_metadata_document() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let host = client_host(fetches.clone()).await;
    let issuer = oauth(true).await;
    let strict = oauth(false).await;
    let n = fetches.clone();
    tokio::task::spawn_blocking(move || {
        let meta: serde_json::Value =
            agent().get(&format!("{issuer}/.well-known/oauth-authorization-server")).call().unwrap().body_mut().read_json().unwrap();
        assert_eq!(meta["client_id_metadata_document_supported"], true);

        // The document names the client; its host is shown next to the name.
        let id = format!("{host}/client.json");
        let (status, page) = authorize(&issuer, &id);
        assert_eq!(status, 200, "{page}");
        assert!(page.contains("<b>Test App</b>") && page.contains("Identified by its registration at <b>127.0.0.1</b>"), "{page}");
        let at = page.find("name=login value=\"").unwrap() + 18;
        let login = page[at..].split('"').next().unwrap();
        let r = agent()
            .post(&format!("{issuer}/oauth/authorize"))
            .send_form([("login", login), ("username", "me"), ("password", "a long passphrase"), ("action", "allow")])
            .unwrap();
        let loc = r.headers()["location"].to_str().unwrap().to_string();
        assert!(loc.starts_with("http://127.0.0.1:5555/cb?code="), "any loopback port: {loc}");
        let q: HashMap<String, String> = form_urlencoded::parse(loc.split_once('?').unwrap().1.as_bytes()).into_owned().collect();
        let mut t = agent()
            .post(&format!("{issuer}/oauth/token"))
            .send_form([
                ("grant_type", "authorization_code"),
                ("client_id", id.as_str()),
                ("code", q["code"].as_str()),
                ("redirect_uri", "http://127.0.0.1:5555/cb"),
                ("code_verifier", VERIFIER),
            ])
            .unwrap();
        assert_eq!(t.status(), 200);
        let tok: serde_json::Value = t.body_mut().read_json().unwrap();
        let who = agent()
            .get(&format!("{issuer}/check"))
            .header("Authorization", &format!("Bearer {}", tok["access_token"].as_str().unwrap()))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap();
        assert_eq!(who, "me");

        // Cached as its Cache-Control says: a second sign-in does not fetch again.
        assert_eq!(authorize(&issuer, &id).0, 200);
        assert_eq!(n.load(Ordering::SeqCst), 1);

        // Documents that break the rules are refused on the page, never redirected to, and the
        // page does not say what the remote server answered (it is not a probe).
        for path in ["/mismatch.json", "/moved.json", "/big.json", "/page.json", "/missing.json"] {
            let (status, page) = authorize(&issuer, &format!("{host}{path}"));
            assert_eq!(status, 400, "{path}");
            assert!(page.contains("could not be loaded"), "{path}: {page}");
            assert!(!page.contains("404") && !page.contains("307") && !page.contains("text/html"), "{path}: {page}");
        }

        // Without the test switch: https only, and never this machine.
        let (status, page) = authorize(&strict, &id);
        assert_eq!(status, 400);
        assert!(page.contains("must be https"), "{page}");
    })
    .await
    .unwrap();
}
