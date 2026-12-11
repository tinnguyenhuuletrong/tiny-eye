//! The login and consent page, and the error page: plain HTML, everything escaped, never framed.

use crate::Field;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

fn esc(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            '\'' => "&#39;".into(),
            c => c.to_string(),
        })
        .collect()
}

const STYLE: &str = "body{font:15px/1.5 system-ui,sans-serif;background:#f4f4f5;color:#18181b;margin:0}\
main{max-width:380px;margin:8vh auto;background:#fff;border:1px solid #e4e4e7;border-radius:10px;padding:28px}\
h1{font-size:19px;margin:0 0 14px}p{margin:0 0 12px}.muted{color:#52525b;font-size:13px}\
.err{background:#fef2f2;color:#991b1b;border:1px solid #fecaca;border-radius:6px;padding:8px 10px}\
label{display:block;font-size:13px;margin:12px 0 4px}input{width:100%;box-sizing:border-box;padding:8px;border:1px solid #d4d4d8;border-radius:6px;font:inherit}\
ul{margin:0 0 12px;padding-left:20px}.row{display:flex;gap:8px;margin-top:18px}button{flex:1;padding:9px;border-radius:6px;border:1px solid #18181b;font:inherit;cursor:pointer}\
.allow{background:#18181b;color:#fff}.deny{background:#fff}";

fn html(status: StatusCode, title: &str, body: &str) -> Response {
    let doc = format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>",
        esc(title)
    );
    let mut r = (status, doc).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    // No scripts, no framing (clickjacking), nothing cached or leaked in a Referer.
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    r
}

pub fn error(service: &str, message: &str) -> Response {
    html(StatusCode::BAD_REQUEST, service, &format!("<h1>{}</h1><p class=err>{}</p>", esc(service), esc(message)))
}

pub fn login(
    service: &str,
    (client, client_host): (&str, Option<&str>),
    destination: &str,
    scopes: &[String],
    login_id: &str,
    fields: &[Field],
    problem: Option<&str>,
) -> Response {
    let mut b = format!("<h1>Sign in to {}</h1><p><b>{}</b> asks to use {} as you, with:</p><ul>", esc(service), esc(client), esc(service));
    for s in scopes {
        b.push_str(&format!("<li>{}</li>", esc(s)));
    }
    // The name is the client's own claim; only a metadata document's host is checked. Say which.
    let who = match client_host {
        Some(h) => format!("Identified by its registration at <b>{}</b>.", esc(h)),
        None => "This application registered itself here; nothing confirms its name.".to_string(),
    };
    b.push_str(&format!("</ul><p class=muted>{who} After you sign in you return to <b>{}</b>.</p>", esc(destination)));
    if let Some(p) = problem {
        b.push_str(&format!("<p class=err>{}</p>", esc(p)));
    }
    b.push_str(&format!("<form method=post action=\"/oauth/authorize\"><input type=hidden name=login value=\"{}\">", esc(login_id)));
    for (i, f) in fields.iter().enumerate() {
        let (kind, auto) = if f.secret { ("password", "current-password") } else { ("text", "username") };
        b.push_str(&format!(
            "<label for=f{i}>{}</label><input id=f{i} name=\"{}\" type={kind} autocomplete={auto}{}>",
            esc(f.label),
            esc(f.name),
            if i == 0 { " autofocus" } else { "" }
        ));
    }
    b.push_str("<div class=row><button class=deny name=action value=deny formnovalidate>Deny</button><button class=allow name=action value=allow>Allow</button></div></form>");
    html(StatusCode::OK, service, &b)
}
