//! Signing in with an email address (or user name) and a password, at the sign-in service a server
//! names for it (`https://auth.example.com`): `POST /auth/login/` gives an access token and a
//! refresh token, `POST /auth/token/refresh/` a new access token. The password goes to that
//! service only, never to the collaboration server, and appears in no log, error or result.
//!
//! What is asked ([`sign_in_request`], [`refresh_request`]) and what an answer means
//! ([`sign_in_answer`], [`refresh_answer`]) are the same everywhere; the desktop sends the request
//! itself ([`sign_in`], [`refresh`]) and the browser build with the page's `fetch` (`web.rs`).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use figcraft_engine::live::Tokens;
use serde::Deserialize;
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
use crate::http;

/// An access token's lifetime when it doesn't say (seconds): renewed after a minute, at worst.
const UNKNOWN_LIFETIME: u64 = 120;

/// How [`sign_in`]'s error starts when the service refused the user name and password (rather
/// than not answering).
pub const WRONG: &str = "that user name and password don't match an account";

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    access: String,
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    refresh: String,
    #[serde(default)]
    refresh_token: String,
}

impl Answer {
    fn tokens(self, refresh_kept: &str) -> Result<Tokens, String> {
        let access = if self.access.is_empty() { self.access_token } else { self.access };
        if access.is_empty() {
            return Err("the sign-in service gave no access token".into());
        }
        let refresh = match (self.refresh.is_empty(), self.refresh_token.is_empty()) {
            (false, _) => self.refresh,
            (true, false) => self.refresh_token,
            // A service that doesn't rotate refresh tokens keeps the one it gave.
            (true, true) => refresh_kept.to_string(),
        };
        let expires_in = lifetime(&access, now()).unwrap_or(UNKNOWN_LIFETIME);
        Ok(Tokens { client_id: String::new(), access, refresh, expires_in })
    }
}

fn now() -> u64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// How long the JWT `access` has left at `now`, from its own `exp` (read, not checked: the server
/// checks the token; the app only needs to know when to renew it).
pub fn lifetime(access: &str, now: u64) -> Option<u64> {
    #[derive(Deserialize)]
    struct Exp {
        exp: u64,
    }
    let payload = access.split('.').nth(1)?;
    let exp: Exp = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?).ok()?;
    Some(exp.exp.saturating_sub(now).max(1))
}

/// The sign-in service's address in the form requests are made to: no trailing slash.
fn base(service: &str) -> &str {
    service.trim().trim_end_matches('/')
}

/// An answer's body as tokens, or why not.
fn tokens(body: &[u8], refresh_kept: &str) -> Result<Tokens, String> {
    serde_json::from_slice::<Answer>(body)
        .map_err(|_| "the sign-in service answered something that isn't a sign-in".to_string())?
        .tokens(refresh_kept)
}

/// Where to `POST` signing in at `service` as `login` (an email address or a user name) with
/// `password`, and the JSON body.
pub fn sign_in_request(service: &str, login: &str, password: &str) -> Result<(String, serde_json::Value), String> {
    let login = login.trim();
    if login.is_empty() || password.is_empty() {
        return Err("give your email address and your password".into());
    }
    let mut body = json!({"username": login, "password": password});
    if login.contains('@') {
        body["email"] = json!(login);
    }
    Ok((format!("{}/auth/login/", base(service)), body))
}

/// What the sign-in service's answer (`status`, `body`) to [`sign_in_request`] means.
pub fn sign_in_answer(status: u16, body: &[u8]) -> Result<Tokens, String> {
    match status {
        200..=299 => tokens(body, ""),
        // A wrong password and an unknown address get the same answer, as the service gives them.
        400 | 401 | 403 => Err(format!("{WRONG}: check them, or choose your password first")),
        429 => Err("too many sign-in attempts: wait a few minutes and try again".into()),
        s => Err(format!("the sign-in service answered {s}: try again later")),
    }
}

/// Where to `POST` for a new access token from refresh token `refresh`, and the JSON body.
pub fn refresh_request(service: &str, refresh: &str) -> (String, serde_json::Value) {
    (format!("{}/auth/token/refresh/", base(service)), json!({"refresh": refresh}))
}

/// What the answer (`status`, `body`) to [`refresh_request`] with `refresh` means.
pub fn refresh_answer(status: u16, body: &[u8], refresh: &str) -> Result<Tokens, String> {
    match status {
        200..=299 => tokens(body, refresh),
        400 | 401 | 403 => Err("your sign-in has expired".into()),
        s => Err(format!("the sign-in service answered {s}")),
    }
}

/// Sign in at `service` as `login` (an email address or a user name) with `password`.
#[cfg(not(target_arch = "wasm32"))]
pub fn sign_in(service: &str, login: &str, password: &str) -> Result<Tokens, String> {
    let (url, body) = sign_in_request(service, login, password)?;
    let r = http::send("POST", &url, &[], Some(&body))?;
    sign_in_answer(r.status, &r.body)
}

/// A new access token from refresh token `refresh`.
#[cfg(not(target_arch = "wasm32"))]
pub fn refresh(service: &str, refresh: &str) -> Result<Tokens, String> {
    let (url, body) = refresh_request(service, refresh);
    let r = http::send("POST", &url, &[], Some(&body))?;
    refresh_answer(r.status, &r.body, refresh)
}

/// Where someone chooses (or resets) their password at `service`: the page it serves for that.
pub fn choose_password_page(service: &str) -> String {
    format!("{}/accounts/password/reset/", base(service))
}
