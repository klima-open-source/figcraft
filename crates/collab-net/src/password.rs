//! Signing in with an email address (or user name) and a password, at the sign-in service a server
//! names for it (`https://auth.example.com`): `POST /auth/login/` gives an access token and a
//! refresh token, `POST /auth/token/refresh/` a new access token. The password goes to that
//! service only, never to the collaboration server, and appears in no log, error or result.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use figcraft_engine::live::Tokens;
use serde::Deserialize;
use serde_json::json;

use crate::http;

/// An access token's lifetime when it doesn't say (seconds): renewed after a minute, at worst.
const UNKNOWN_LIFETIME: u64 = 120;

/// How [`sign_in`]'s error starts when the service refused the email address and password (rather
/// than not answering).
pub const WRONG: &str = "that email address and password don't match an account";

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
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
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

/// The answer's body as tokens, or why not.
fn tokens(r: &http::Response, refresh_kept: &str) -> Result<Tokens, String> {
    serde_json::from_slice::<Answer>(&r.body)
        .map_err(|_| "the sign-in service answered something that isn't a sign-in".to_string())?
        .tokens(refresh_kept)
}

/// Sign in at `service` as `login` (an email address or a user name) with `password`.
pub fn sign_in(service: &str, login: &str, password: &str) -> Result<Tokens, String> {
    let login = login.trim();
    if login.is_empty() || password.is_empty() {
        return Err("give your email address and your password".into());
    }
    let mut body = json!({"username": login, "password": password});
    if login.contains('@') {
        body["email"] = json!(login);
    }
    let r = http::send("POST", &format!("{}/auth/login/", base(service)), &[], Some(&body))?;
    match r.status {
        200..=299 => tokens(&r, ""),
        // A wrong password and an unknown address get the same answer, as the service gives them.
        400 | 401 | 403 => Err(format!("{WRONG}: check them, or choose your password first")),
        429 => Err("too many sign-in attempts: wait a few minutes and try again".into()),
        s => Err(format!("the sign-in service answered {s}: try again later")),
    }
}

/// A new access token from refresh token `refresh`.
pub fn refresh(service: &str, refresh: &str) -> Result<Tokens, String> {
    let r = http::send("POST", &format!("{}/auth/token/refresh/", base(service)), &[], Some(&json!({"refresh": refresh})))?;
    match r.status {
        200..=299 => tokens(&r, refresh),
        400 | 401 | 403 => Err("your sign-in has expired".into()),
        s => Err(format!("the sign-in service answered {s}")),
    }
}

/// Where someone chooses (or resets) their password at `service`: the page it serves for that.
pub fn choose_password_page(service: &str) -> String {
    format!("{}/accounts/password/reset/", base(service))
}
