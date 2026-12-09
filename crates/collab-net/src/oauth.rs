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
            ("client_id", &client_id),
            ("redirect_uri", &redirect),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &state),
            ("resource", resource),
            ("scope", "offline_access"),
        ])
    );
    http::Url::parse(&url)?;
    browser(&url)?;
    let code = wait_for_code(&listener, &state, SIGN_IN_WAIT)?;
    let answer: TokenAnswer = http::post_form(
        &p.token_endpoint,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("client_id", &client_id),
            ("code_verifier", &verifier),
            ("resource", resource),
        ],
    )?
    .json("the sign-in provider")?;
    Ok(Tokens { client_id, access: answer.access_token, refresh: answer.refresh_token, expires_in: answer.expires_in })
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
    if p.registration_endpoint.is_empty() {
        return Err("the sign-in provider doesn't let apps register themselves: ask the server's operator".into());
    }
    #[derive(Deserialize)]
    struct Registered {
        client_id: String,
    }
    let body = serde_json::json!({
        "client_name": "Kligma",
        "redirect_uris": ["http://127.0.0.1/signed-in"],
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

/// The page the browser shows once it is back.
const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Kligma</title><body style=\"font:16px system-ui;margin:3em\"><h1>You're signed in</h1><p>You can close this tab and go back to Kligma.</p>";
const FAILED_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Kligma</title><body style=\"font:16px system-ui;margin:3em\"><h1>Sign-in didn't finish</h1><p>Go back to Kligma and try again.</p>";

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
            respond(&mut sock, 400, FAILED_PAGE);
            continue;
        }
        if let Some(error) = get("error") {
            respond(&mut sock, 200, FAILED_PAGE);
            let said = get("error_description").unwrap_or(error);
            let said: String = said.chars().filter(|c| !c.is_control()).take(200).collect();
            return Err(format!("the sign-in was refused: {said}"));
        }
        let Some(code) = get("code").filter(|c| !c.is_empty()) else {
            respond(&mut sock, 400, FAILED_PAGE);
            return Err("the sign-in provider sent the browser back without a code".into());
        };
        respond(&mut sock, 200, DONE_PAGE);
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
