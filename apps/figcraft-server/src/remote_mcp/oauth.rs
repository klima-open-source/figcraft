//! The remote MCP server's own OAuth 2.1 authorization server, which AI assistants on the web
//! (custom connectors) sign people in with: dynamic client registration (RFC 7591), the
//! authorization code flow with PKCE S256 only, rotating refresh tokens and revocation (RFC 7009).
//!
//! People sign in on its page with their email address and password at the server's sign-in
//! service (`accounts_password_base`), the same as in the app: the page never keeps the password,
//! only what the service gives back. What the assistant holds are tokens of this server's own,
//! random and opaque, each standing for that sign-in: an access token for an hour (in memory) and
//! a refresh token (kept on disk as its SHA-256, with the service's tokens). Every request to the
//! hub is made with the service's access token, so the hub checks who it is, as for the app.
//!
//! This module keeps the state and its rules; [`super`] reads the requests and writes the answers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Where the registered clients and the refresh grants are kept, in the data directory.
pub const STATE_FILE: &str = "mcp-oauth.json";
/// Most registered clients kept (registering one more forgets the one unused longest).
pub const MAX_CLIENTS: usize = 2000;
/// Most refresh grants kept (one more ends the one unused longest).
pub const MAX_GRANTS: usize = 5000;
/// Most redirect addresses one client registers.
pub const MAX_REDIRECTS: usize = 8;
/// How long an access token lasts (seconds).
pub const ACCESS_LIFETIME: u64 = 3600;
/// How long a refresh grant lasts without being used (seconds).
pub const GRANT_IDLE: u64 = 30 * 24 * 3600;
/// How long a code, and the sign-in page it comes from, may wait (seconds).
pub const CODE_LIFETIME: u64 = 600;
/// Most sign-in pages and codes waiting at once.
pub const MAX_PENDING: usize = 1024;

/// A registered client.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Client {
    pub name: String,
    pub redirect_uris: Vec<String>,
    /// SHA-256 of its secret (base64url) for a confidential client; empty: a public one.
    pub secret_hash: String,
    pub created: u64,
    pub used: u64,
}

/// Who signed in, and the sign-in service's tokens for them.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Person {
    pub id: String,
    pub email: String,
    pub name: String,
    /// The sign-in service's access token, when it expires (seconds since 1970) and its refresh
    /// token (empty: none).
    pub access: String,
    pub expires: u64,
    pub refresh: String,
}

impl std::fmt::Debug for Person {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Person").field("id", &self.id).field("email", &self.email).finish_non_exhaustive()
    }
}

/// A refresh grant: what a refresh token stands for.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Grant {
    pub client: String,
    pub person: Person,
    pub created: u64,
    pub used: u64,
}

/// What is kept on disk.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    clients: HashMap<String, Client>,
    /// By the SHA-256 of the refresh token.
    grants: HashMap<String, Grant>,
}

/// An authorization request, checked: what the sign-in page carries through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthRequest {
    pub client: String,
    pub redirect_uri: String,
    pub state: String,
    pub challenge: String,
}

/// A code waiting to be traded.
#[derive(Clone, Debug)]
struct Code {
    request: AuthRequest,
    person: Person,
    at: u64,
}

/// The tokens a successful token request gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issued {
    pub access: String,
    pub refresh: String,
    pub expires_in: u64,
}

/// An OAuth error: its code (`invalid_grant`…) and description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthError {
    pub code: &'static str,
    pub description: String,
}

impl OAuthError {
    pub fn new(code: &'static str, description: impl Into<String>) -> Self {
        Self { code, description: description.into() }
    }
}

/// The authorization server's state.
#[derive(Default)]
pub struct State {
    file: Option<PathBuf>,
    saved: Saved,
    /// Sign-in pages shown, by their one-use nonce: the request and when.
    pages: HashMap<String, (AuthRequest, u64)>,
    codes: HashMap<String, Code>,
    /// Access tokens by their SHA-256: the grant's key and when the token expires.
    access: HashMap<String, (String, u64)>,
}

/// SHA-256 of `secret`, base64url.
pub fn hash(secret: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(secret.as_bytes()))
}

/// `bytes` random bytes as base64url.
pub fn random(bytes: usize) -> Result<String, String> {
    let mut b = vec![0u8; bytes];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).map_err(|_| "no randomness on this machine".to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

/// Whether two secrets are equal, in a time that doesn't depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Whether `uri` may be a client's redirect address: https anywhere, http only to this machine
/// (a desktop client's loopback), never with a fragment, user or whitespace.
pub fn redirect_ok(uri: &str) -> bool {
    if uri.len() > 2000 || uri.contains('#') || uri.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some((scheme, rest)) = uri.split_once("://") else { return false };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let (host, port) = if authority.starts_with('[') {
        match authority.find(']') {
            Some(end) => (&authority[..=end], authority[end + 1..].strip_prefix(':')),
            None => return false,
        }
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if port.is_some_and(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return false;
    }
    match scheme {
        "https" => true,
        "http" => matches!(host, "127.0.0.1" | "localhost" | "[::1]"),
        _ => false,
    }
}

/// Whether `verifier` is the PKCE S256 verifier of `challenge`.
pub fn pkce_ok(verifier: &str, challenge: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && verifier.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c))
        && same(&URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())), challenge)
}

impl State {
    /// The state kept in `dir` (a fresh one when there is none, or it can't be read: everyone signs
    /// in again).
    pub fn load(dir: &Path) -> State {
        let file = dir.join(STATE_FILE);
        let saved = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        State { file: Some(file), saved, ..State::default() }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        match serde_json::to_vec(&self.saved) {
            Ok(bytes) => {
                if let Err(e) = crate::disk::write_atomic_private(file, &bytes) {
                    log::warn!("remote mcp: can't keep its sign-ins in {}: {e}", file.display());
                }
            }
            Err(e) => log::warn!("remote mcp: can't write its sign-ins: {e}"),
        }
    }

    /// Drop what has expired.
    fn sweep(&mut self, now: u64) {
        self.pages.retain(|_, (_, at)| now.saturating_sub(*at) < CODE_LIFETIME);
        self.codes.retain(|_, c| now.saturating_sub(c.at) < CODE_LIFETIME);
        self.access.retain(|_, (_, exp)| *exp > now);
        let before = self.saved.grants.len();
        self.saved.grants.retain(|_, g| now.saturating_sub(g.used) < GRANT_IDLE);
        if self.saved.grants.len() != before {
            self.save();
        }
    }

    /// Register a client (RFC 7591): its id, and its secret when `confidential`.
    pub fn register(&mut self, name: &str, redirect_uris: &[String], confidential: bool, now: u64) -> Result<(String, Option<String>), OAuthError> {
        if redirect_uris.is_empty() || redirect_uris.len() > MAX_REDIRECTS || !redirect_uris.iter().all(|u| redirect_ok(u)) {
            return Err(OAuthError::new(
                "invalid_redirect_uri",
                format!("give 1 to {MAX_REDIRECTS} redirect addresses: https://, or http:// to this machine only"),
            ));
        }
        let id = format!("kmcp-{}", random(16).map_err(|e| OAuthError::new("server_error", e))?);
        let secret = if confidential { Some(random(32).map_err(|e| OAuthError::new("server_error", e))?) } else { None };
        if self.saved.clients.len() >= MAX_CLIENTS
            && let Some(oldest) = self.saved.clients.iter().min_by_key(|(_, c)| c.used).map(|(k, _)| k.clone())
        {
            self.saved.clients.remove(&oldest);
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
        self.saved.clients.insert(
            id.clone(),
            Client {
                name,
                redirect_uris: redirect_uris.to_vec(),
                secret_hash: secret.as_deref().map(hash).unwrap_or_default(),
                created: now,
                used: now,
            },
        );
        self.save();
        Ok((id, secret))
    }

    /// The client `id`, when registered.
    pub fn client(&self, id: &str) -> Option<&Client> {
        self.saved.clients.get(id)
    }

    /// Check an authorization request's parameters. `Err` with `true` when the error may go back
    /// to the redirect address (the client and the address are known), `false` when it must be
    /// shown on the page instead (RFC 6749 §4.1.2.1).
    pub fn check_request(&self, q: &dyn Fn(&str) -> Option<String>, resource: &str) -> Result<AuthRequest, (bool, OAuthError)> {
        let client = q("client_id").unwrap_or_default();
        let Some(c) = self.client(&client) else {
            return Err((false, OAuthError::new("invalid_client", "this app isn't registered here: add the connector again")));
        };
        let redirect_uri = match q("redirect_uri") {
            Some(u) if c.redirect_uris.contains(&u) => u,
            None if c.redirect_uris.len() == 1 => c.redirect_uris[0].clone(),
            _ => return Err((false, OAuthError::new("invalid_request", "the redirect address isn't one this app registered"))),
        };
        let fail = |code, d: &str| Err((true, OAuthError::new(code, d)));
        if q("response_type").as_deref() != Some("code") {
            return fail("unsupported_response_type", "only response_type=code");
        }
        if q("code_challenge_method").as_deref() != Some("S256") {
            return fail("invalid_request", "PKCE with code_challenge_method=S256 is required");
        }
        let challenge = q("code_challenge").unwrap_or_default();
        if challenge.len() != 43 || !challenge.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return fail("invalid_request", "code_challenge must be a SHA-256 in base64url");
        }
        if let Some(r) = q("resource").filter(|r| !r.is_empty())
            && r.trim_end_matches('/') != resource
        {
            return fail("invalid_target", "this server only gives tokens for itself");
        }
        let state = q("state").unwrap_or_default();
        if state.len() > 1000 {
            return fail("invalid_request", "state is too long");
        }
        Ok(AuthRequest { client, redirect_uri, state, challenge })
    }

    /// Remember the sign-in page shown for `request`: the nonce its form sends back.
    pub fn page(&mut self, request: AuthRequest, now: u64) -> Result<String, String> {
        self.sweep(now);
        if self.pages.len() >= MAX_PENDING {
            return Err("too many sign-ins under way: try again in a few minutes".into());
        }
        let nonce = random(24)?;
        self.pages.insert(nonce.clone(), (request, now));
        Ok(nonce)
    }

    /// The request of the sign-in page with `nonce`, still open (it stays open until it succeeds).
    pub fn page_request(&mut self, nonce: &str, now: u64) -> Option<AuthRequest> {
        self.sweep(now);
        self.pages.get(nonce).map(|(r, _)| r.clone())
    }

    /// `person` signed in on the page `nonce`: it closes, and a code is made for its request.
    pub fn signed_in(&mut self, nonce: &str, person: Person, now: u64) -> Result<(AuthRequest, String), String> {
        let (request, _) = self.pages.remove(nonce).ok_or("this sign-in page has expired: start again from your assistant")?;
        if self.codes.len() >= MAX_PENDING {
            return Err("too many sign-ins under way: try again in a few minutes".into());
        }
        let code = random(32)?;
        self.codes.insert(hash(&code), Code { request: request.clone(), person, at: now });
        if let Some(c) = self.saved.clients.get_mut(&request.client) {
            c.used = now;
        }
        Ok((request, code))
    }

    /// Whether `secret` is client `id`'s (always, for a public client).
    pub fn client_authenticated(&self, id: &str, secret: Option<&str>) -> bool {
        match self.client(id) {
            Some(c) if c.secret_hash.is_empty() => true,
            Some(c) => secret.is_some_and(|s| same(&hash(s), &c.secret_hash)),
            None => false,
        }
    }

    /// Trade a code (authorization_code grant).
    pub fn exchange(&mut self, code: &str, client: &str, redirect_uri: Option<&str>, verifier: &str, now: u64) -> Result<Issued, OAuthError> {
        self.sweep(now);
        let c = self.codes.remove(&hash(code)).ok_or_else(|| OAuthError::new("invalid_grant", "the code is unknown, used or expired"))?;
        if c.request.client != client {
            return Err(OAuthError::new("invalid_grant", "the code is another app's"));
        }
        if redirect_uri.is_some_and(|u| u != c.request.redirect_uri) {
            return Err(OAuthError::new("invalid_grant", "redirect_uri doesn't match the authorization request"));
        }
        if !pkce_ok(verifier, &c.request.challenge) {
            return Err(OAuthError::new("invalid_grant", "code_verifier doesn't match the code_challenge"));
        }
        self.grant(Grant { client: client.to_string(), person: c.person, created: now, used: now }, now)
    }

    /// Keep `grant` under a new refresh token, with a new access token.
    fn grant(&mut self, grant: Grant, now: u64) -> Result<Issued, OAuthError> {
        let refresh = random(32).map_err(|e| OAuthError::new("server_error", e))?;
        let access = random(32).map_err(|e| OAuthError::new("server_error", e))?;
        let key = hash(&refresh);
        if self.saved.grants.len() >= MAX_GRANTS
            && let Some(oldest) = self.saved.grants.iter().min_by_key(|(_, g)| g.used).map(|(k, _)| k.clone())
        {
            self.saved.grants.remove(&oldest);
            self.access.retain(|_, (g, _)| *g != oldest);
        }
        self.saved.grants.insert(key.clone(), grant);
        self.access.insert(hash(&access), (key, now + ACCESS_LIFETIME));
        self.save();
        Ok(Issued { access, refresh, expires_in: ACCESS_LIFETIME })
    }

    /// Trade a refresh token (refresh_token grant): it is replaced by a new one.
    pub fn refresh(&mut self, refresh: &str, client: &str, now: u64) -> Result<Issued, OAuthError> {
        self.sweep(now);
        let key = hash(refresh);
        match self.saved.grants.get(&key) {
            Some(g) if g.client == client => {}
            Some(_) => return Err(OAuthError::new("invalid_grant", "the refresh token is another app's")),
            None => return Err(OAuthError::new("invalid_grant", "the refresh token is unknown or expired: sign in again")),
        }
        let Some(mut g) = self.saved.grants.remove(&key) else { return Err(OAuthError::new("invalid_grant", "sign in again")) };
        self.access.retain(|_, (k, _)| *k != key);
        g.used = now;
        self.grant(g, now)
    }

    /// Forget a refresh or access token (RFC 7009): with a refresh token, its grant ends.
    pub fn revoke(&mut self, token: &str) {
        let key = hash(token);
        if self.saved.grants.remove(&key).is_some() {
            self.access.retain(|_, (k, _)| *k != key);
            self.save();
        } else {
            self.access.remove(&key);
        }
    }

    /// The grant access token `token` stands for, and its key.
    pub fn bearer(&mut self, token: &str, now: u64) -> Option<(String, Grant)> {
        let (key, exp) = self.access.get(&hash(token))?.clone();
        if exp <= now {
            self.access.remove(&hash(token));
            return None;
        }
        let g = self.saved.grants.get(&key)?.clone();
        Some((key, g))
    }

    /// The sign-in service gave grant `key` new tokens.
    pub fn renewed(&mut self, key: &str, person: Person) {
        if let Some(g) = self.saved.grants.get_mut(key) {
            g.person = person;
            self.save();
        }
    }

    /// Grant `key` can't be renewed any more (the sign-in service refused it): it ends.
    pub fn end(&mut self, key: &str) {
        if self.saved.grants.remove(key).is_some() {
            self.access.retain(|_, (k, _)| k != key);
            self.save();
        }
    }
}
