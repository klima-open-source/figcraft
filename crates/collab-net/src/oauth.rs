//! Signing in with a server's identity provider (native): OAuth 2.1 for a native app (RFC 8252).
//! The app registers itself with the provider once (dynamic client registration, RFC 7591, as a
//! public client: it keeps no secret), then for each sign-in opens the provider's page in the
//! browser with a PKCE challenge (S256) and a redirect to a port of its own on 127.0.0.1, waits
//! there for the code the provider sends the browser back with, and trades it for an access token
//! for the server (`resource`, RFC 8707) and a refresh token. Tokens never appear in logs or
//! errors; the browser only ever sees the code, which is useless without the verifier the app kept.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use figcraft_engine::live::Tokens;
use serde::Deserialize;

use crate::http;

/// How long the app waits for the person to finish signing in in the browser.
pub const SIGN_IN_WAIT: Duration = Duration::from_secs(300);

/// What opens a web page in the browser (the system's, unless a test gives another).
pub type Browser = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// The system's browser.
pub fn system_browser() -> Browser {
    Arc::new(|url: &str| webbrowser::open(url).map_err(|e| format!("couldn't open the browser ({e}): open {url} yourself")))
}

/// The provider's endpoints (its RFC 8414 metadata).
#[derive(Clone, Debug, Deserialize)]
pub struct Provider {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default)]
    pub registration_endpoint: String,
    #[serde(default)]
    pub revocation_endpoint: String,
}

/// The provider at `issuer`.
pub fn provider(issuer: &str) -> Result<Provider, String> {
    let issuer = issuer.trim().trim_end_matches('/');
    let p: Provider = http::get(&format!("{issuer}/.well-known/oauth-authorization-server"))?.json("the sign-in provider")?;
    if p.issuer.trim_end_matches('/') != issuer {
        return Err(format!("the sign-in provider at {issuer} calls itself {}", p.issuer));
    }
    Ok(p)
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_in: u64,
}

/// Sign in with the provider at `issuer` for `resource`, as client `client_id` (empty: register
/// first). Opens the sign-in page with `browser`, waits up to [`SIGN_IN_WAIT`] for the person.
pub fn sign_in(issuer: &str, resource: &str, client_id: &str, browser: &Browser) -> Result<Tokens, String> {
    let p = provider(issuer)?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("can't wait for the browser on this computer ({e})"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}/signed-in");
    let client_id = if client_id.trim().is_empty() { register(&p)? } else { client_id.trim().to_string() };
    let start = start_web(&p, &client_id, &redirect, resource)?;
    browser(&start.url)?;
    let code = wait_for_code(&listener, &start.state, SIGN_IN_WAIT)?;
    finish_web(&p, &client_id, &redirect, &code, &start.verifier, resource)
}

/// A sign-in started for a page that comes back to `redirect`: the provider's page to send the
/// browser to, and what to keep until it comes back (the `state` it must bring, and the PKCE
/// verifier to trade its code with). Neither may reach the browser except through `url`.
pub struct WebSignIn {
    pub url: String,
    pub state: String,
    pub verifier: String,
}

/// Start a sign-in for `resource` as client `client_id`, coming back to `redirect`.
pub fn start_web(p: &Provider, client_id: &str, redirect: &str, resource: &str) -> Result<WebSignIn, String> {
    let verifier = random(32)?;
    let challenge = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
    let state = random(16)?;
    let q = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| format!("{k}={}", http::encode(v))).collect::<Vec<_>>().join("&");
    let sep = if p.authorization_endpoint.contains('?') { '&' } else { '?' };
    let url = format!(
        "{}{sep}{}",
        p.authorization_endpoint,
        q(&[
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", redirect),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &state),
            ("resource", resource),
            ("scope", "offline_access"),
        ])
    );
    http::Url::parse(&url)?;
    Ok(WebSignIn { url, state, verifier })
}

/// Trade the `code` a sign-in came back with for tokens (the `verifier` it started with).
pub fn finish_web(p: &Provider, client_id: &str, redirect: &str, code: &str, verifier: &str, resource: &str) -> Result<Tokens, String> {
    let answer: TokenAnswer = http::post_form(
        &p.token_endpoint,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("client_id", client_id),
            ("code_verifier", verifier),
            ("resource", resource),
        ],
    )?
    .json("the sign-in provider")?;
    Ok(Tokens { client_id: client_id.to_string(), access: answer.access_token, refresh: answer.refresh_token, expires_in: answer.expires_in })
}

/// Register a web page that comes back to `redirect` (an `https://` address the provider allows)
/// as a public client named `name`: its client id.
pub fn register_web(p: &Provider, name: &str, redirect: &str) -> Result<String, String> {
    register_with(p, name, redirect)
}

/// New tokens for `resource` with refresh token `refresh` (it changes with each use).
pub fn refresh(issuer: &str, resource: &str, client_id: &str, refresh: &str) -> Result<Tokens, String> {
    let p = provider(issuer)?;
    let answer: TokenAnswer = http::post_form(
        &p.token_endpoint,
        &[("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", client_id), ("resource", resource)],
    )?
    .json("the sign-in provider")
    .map_err(|e| format!("{e} (sign in again)"))?;
    Ok(Tokens { client_id: client_id.to_string(), access: answer.access_token, refresh: answer.refresh_token, expires_in: answer.expires_in })
}

/// Tell the provider a refresh token is no longer used (signing out). Best effort: a provider
/// that can't be reached lets it expire.
pub fn revoke(issuer: &str, client_id: &str, refresh: &str) -> Result<(), String> {
    let p = provider(issuer)?;
    if p.revocation_endpoint.is_empty() {
        return Ok(());
    }
    let r = http::post_form(&p.revocation_endpoint, &[("token", refresh), ("token_type_hint", "refresh_token"), ("client_id", client_id)])?;
    if (200..300).contains(&r.status) { Ok(()) } else { Err(format!("the sign-in provider answered {}", r.status)) }
}

/// Register this app with the provider as a public client that comes back on any port of
/// 127.0.0.1 (RFC 8252 §7.3): its client id.
fn register(p: &Provider) -> Result<String, String> {
    register_with(p, "Kligma", "http://127.0.0.1/signed-in")
}

fn register_with(p: &Provider, name: &str, redirect: &str) -> Result<String, String> {
    if p.registration_endpoint.is_empty() {
        return Err("the sign-in provider doesn't let apps register themselves: ask the server's operator".into());
    }
    #[derive(Deserialize)]
    struct Registered {
        client_id: String,
    }
    let body = serde_json::json!({
        "client_name": name,
        "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    let r: Registered = http::post_json(&p.registration_endpoint, &body)?.json("the sign-in provider")?;
    Ok(r.client_id)
}

/// `bytes` random bytes, as base64url.
fn random(bytes: usize) -> Result<String, String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| format!("no randomness on this computer ({e})"))?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

/// The page the browser shows once it is back: signed in, or not.
fn result_page(signed_in: bool) -> String {
    let (mark, title, text) = if signed_in {
        (PAGE_CHECK, "You're signed in", "You can close this tab and go back to Kligma.")
    } else {
        (PAGE_CROSS, "Sign-in didn't finish", "Go back to Kligma and try again.")
    };
    PAGE.replace("{state}", if signed_in { "ok" } else { "failed" })
        .replace("{logo}", LOGO)
        .replace("{mark}", mark)
        .replace("{title}", title)
        .replace("{text}", text)
}

/// The Kligma logo (`assets/app-icon/kligma-light.svg` without its tile) in a card, light or dark
/// as the system is. Self-contained: the page loads nothing else.
const PAGE: &str = concat!(
    "<!doctype html><html lang=en><head><meta charset=utf-8>",
    "<meta name=viewport content=\"width=device-width, initial-scale=1\"><meta name=color-scheme content=\"light dark\">",
    "<title>{title} · Kligma</title><style>",
    ":root{--bg:#f5f6f8;--surface:#fff;--ink:#1a1d24;--muted:#5b5f69;--line:#d3d8e2;--violet:#8b5cf6;--ok:#02da96;--failed:#b42335;--on-mark:#0b0b0c}",
    "@media (prefers-color-scheme:dark){:root{--bg:#0d0e11;--surface:#14161b;--ink:#f2f3f5;--muted:#a0a3ac;--line:#2b3039;--violet:#a78bfa;--failed:#f58f99}}",
    "*{box-sizing:border-box}html,body{height:100%}",
    "body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.5 system-ui,-apple-system,\"Segoe UI\",sans-serif;",
    "display:grid;place-items:center;padding:24px 16px;-webkit-font-smoothing:antialiased}",
    "main{width:100%;max-width:400px;text-align:center}",
    ".logo{display:block;height:64px;width:auto;margin:0 auto 28px}.logo .i{fill:var(--ink)}.logo .v{fill:var(--violet)}",
    ".card{background:var(--surface);border:1px solid var(--line);border-radius:12px;padding:36px 28px 32px}",
    ".mark{width:48px;height:48px;border-radius:50%;display:grid;place-items:center;margin:0 auto 20px;color:var(--on-mark)}",
    ".ok .mark{background:var(--ok)}.failed .mark{background:var(--failed);color:#fff}",
    ".mark svg{width:24px;height:24px}",
    "h1{font-size:22px;line-height:1.25;font-weight:700;margin:0 0 8px;letter-spacing:-.01em;text-wrap:balance}",
    "p{color:var(--muted);margin:0;text-wrap:pretty}",
    "</style></head><body class={state}><main>",
    "{logo}",
    "<div class=card role=status><div class=mark aria-hidden=true>{mark}</div><h1>{title}</h1><p>{text}</p></div>",
    "</main></body></html>",
);
const PAGE_CHECK: &str = "<svg viewBox=\"0 0 24 24\" fill=none stroke=currentColor stroke-width=3 stroke-linecap=round stroke-linejoin=round><path d=\"M5 12.5l4.5 4.5L19 7.5\"/></svg>";
const PAGE_CROSS: &str =
    "<svg viewBox=\"0 0 24 24\" fill=none stroke=currentColor stroke-width=3 stroke-linecap=round><path d=\"M7 7l10 10M17 7L7 17\"/></svg>";
/// The Kligma logo as inline SVG (`assets/app-icon/kligma-light.svg` without its tile): class
/// `logo`, its letters class `i` and its violet `MA` class `v`, for a page to colour.
pub const LOGO: &str = r##"<svg class="logo" viewBox="-2 -2 152 130" role="img" aria-label="Kligma"><path d="M90.0263 7.41027C90.1148 8.14271 90.9045 8.56422 91.5628 8.23247L96.1421 5.91937L93.8433 10.4727C93.5103 11.131 93.9331 11.9207 94.6642 12.0092L102.032 12.9042L94.6486 13.8006C93.9162 13.889 93.4947 14.6787 93.8264 15.337L96.1408 19.9203L91.5576 17.6059C90.8993 17.2728 90.1096 17.6957 90.0211 18.4281L89.1248 25.811L88.2297 18.4437C88.1412 17.7113 87.3516 17.2898 86.6933 17.6215L82.1399 19.9216L84.453 15.3409C84.7861 14.6826 84.3633 13.8929 83.6308 13.8045L76.2192 12.9055L83.6165 12.0079C84.3489 11.9194 84.7704 11.1297 84.4387 10.4714L82.1412 5.92067L86.692 8.21946C87.3503 8.55251 88.1399 8.1297 88.2284 7.39726L89.1261 0L90.025 7.41157L90.0263 7.41027Z" class="i"/><path d="M84.5623 72.4647V29.4614H93.6612V72.4647H84.5623Z" class="i"/><path d="M46.0891 72.4803V29.4614H55.1711V63.6025H73.4119V72.4803H46.0891Z" class="i"/><path d="M9.10802 45.0599L23.0309 29.4874L34.4572 29.4822L18.4502 47.3965L36.3072 72.505H25.158L11.3548 53.1337L9.10802 55.6263V72.505H0V29.4614H9.10802V45.0599Z" class="i"/><path transform="translate(89.552 -19.013) scale(0.60592)" d="M 58.8 151.2 Q 42.2 151.2 33.55 142.4 Q 24.9 133.6 24.9 115.6 Q 24.9 103.7 29.150002 95.84999 Q 33.4 88 41.550003 84.049995 Q 49.699997 80.1 61.2 80.1 Q 68.100006 80.1 74.2 81.7 Q 80.3 83.299995 85 86.450005 Q 89.700005 89.6 92.3 94.35 Q 94.9 99.1 94.9 105.49999 L 77.3 105.49999 Q 77.3 102.8 76.100006 100.649994 Q 74.9 98.50001 72.75 97.05 Q 70.600006 95.6 67.8 94.85 Q 65 94.1 61.9 94.1 Q 57.3 94.1 53.75 95.3 Q 50.2 96.5 47.9 99 Q 45.6 101.49999 44.45 105.1 Q 43.300003 108.7 43.300003 113.49999 L 43.300003 117.899994 Q 43.300003 124.3 45.300003 128.6 Q 47.300003 132.9 51.350002 135.05 Q 55.4 137.2 61.3 137.2 Q 65.9 137.2 69.55 135.8 Q 73.2 134.4 75.350006 131.75 Q 77.5 129.1 77.5 125.4 L 77.5 124.9 L 59 124.9 L 59 112.3 L 94.9 112.3 L 94.9 150 L 84.5 150 L 82.8 142.8 Q 79.7 145.6 76.15 147.5 Q 72.600006 149.4 68.350006 150.3 Q 64.100006 151.2 58.8 151.2 Z" class="i"/><g transform="translate(25.9 0)"><path d="M37.4416 125.89H46.5626V82.8708H43.5132L23.2742 111.389L3.06376 82.8708H0V125.89H9.10802V105.259L23.2143 125.278H23.3366L37.4429 105.259V125.89H37.4416Z" class="v"/><path d="M77.6477 82.8708L96.1538 125.917H86.6178L83.1104 117.012H67.7226L64.2153 125.917H54.6948L73.1854 82.8708H77.649H77.6477ZM70.6342 109.616H80.1962L75.423 97.4559L70.6342 109.616Z" class="v"/></g></svg>"##;

/// Wait on `listener` for the browser to come back with the code for `state`. Requests that aren't
/// the redirect (a favicon, a stray visit) are answered and ignored.
fn wait_for_code(listener: &TcpListener, state: &str, wait: Duration) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let until = Instant::now() + wait;
    loop {
        if Instant::now() >= until {
            return Err("the sign-in wasn't finished in the browser in time: try again".into());
        }
        let mut sock = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(e) => return Err(format!("couldn't hear back from the browser ({e})")),
        };
        let Some(path) = read_request_path(&mut sock) else { continue };
        let Some(query) = path.strip_prefix("/signed-in?").or_else(|| path.strip_prefix("/signed-in/?")) else {
            respond(&mut sock, 404, "");
            continue;
        };
        let params: Vec<(String, String)> =
            query.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (http::decode(k), http::decode(v))).collect();
        let get = |name: &str| params.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        if get("state").as_deref() != Some(state) {
            // Not this sign-in's answer (an old tab, someone else's page): keep waiting.
            respond(&mut sock, 400, &result_page(false));
            continue;
        }
        if let Some(error) = get("error") {
            respond(&mut sock, 200, &result_page(false));
            let said = get("error_description").unwrap_or(error);
            let said: String = said.chars().filter(|c| !c.is_control()).take(200).collect();
            return Err(format!("the sign-in was refused: {said}"));
        }
        let Some(code) = get("code").filter(|c| !c.is_empty()) else {
            respond(&mut sock, 400, &result_page(false));
            return Err("the sign-in provider sent the browser back without a code".into());
        };
        respond(&mut sock, 200, &result_page(true));
        return Ok(code);
    }
}

/// The path of a request's first line (`GET /path HTTP/1.1`), read within a few seconds.
fn read_request_path(sock: &mut TcpStream) -> Option<String> {
    sock.set_nonblocking(false).ok()?;
    sock.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16 << 10 {
        match sock.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let line = text.lines().next()?;
    let mut parts = line.split(' ');
    (parts.next()? == "GET").then(|| parts.next().map(str::to_string)).flatten()
}

fn respond(sock: &mut TcpStream, status: u16, page: &str) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        page.len()
    );
    let _ = sock.write_all(head.as_bytes()).and_then(|()| sock.write_all(page.as_bytes()));
}
