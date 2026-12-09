//! Accounts: people sign in with the identity provider the operator names (`accounts_issuer`, an
//! OAuth 2.1 authorization server such as `https://auth.example.com`) and present its access token
//! when they open an account connection. The server checks the token itself: an RS256 JWT signed
//! by one of the provider's keys (its `jwks_uri`), issued by it (`iss`), for this server (`aud` is
//! `accounts_resource`), not expired, and with the scope the operator asks for. Nothing is asked of
//! the provider per connection: its keys are fetched in the background at startup, every hour,
//! and when a token names a key the server doesn't know yet (a rotation), at most once a minute.
//!
//! A token is never logged or kept; only who it names (the provider's `sub`, the email address
//! and the name) reaches the store.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use figcraft_collab::message::Account;
use figcraft_collab_net::http;
use serde::Deserialize;

/// How long a token may be past its expiry, or before its start, for clocks that differ a little.
const LEEWAY: u64 = 60;

/// How often the provider's keys are fetched again.
const REFRESH_EVERY: Duration = Duration::from_secs(3600);

/// The soonest the keys are fetched again because a token named one the server doesn't know.
const REFRESH_AT_MOST: Duration = Duration::from_secs(60);

/// What people are told when the provider's keys haven't been fetched (yet).
pub const NO_KEYS: &str = "this server can't check sign-ins right now (it couldn't reach its identity provider): try again in a minute";

/// Where people sign in, and what the server asks of their tokens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountsConfig {
    /// The provider's issuer URL (no trailing slash).
    pub issuer: String,
    /// The OAuth resource the tokens are for: their `aud`.
    pub resource: String,
    /// A scope the tokens must carry (empty: any).
    pub scope: String,
}

/// One of the provider's signing keys (an RSA public key).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub n: Vec<u8>,
    pub e: Vec<u8>,
}

/// Checks access tokens against the provider's keys.
#[derive(Clone)]
pub struct Verifier {
    cfg: AccountsConfig,
    keys: Arc<RwLock<HashMap<String, Key>>>,
    /// Asks the background fetcher for the keys now (a token named one not known).
    refresh: Option<Sender<()>>,
}

impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verifier").field("cfg", &self.cfg).finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    #[serde(default)]
    kid: String,
    #[serde(default)]
    typ: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    /// Whether it names `resource`. Providers compare resources without a trailing slash and with
    /// the scheme and host in lower case (RFC 8707 leaves the form to them), so this does too.
    fn has(&self, resource: &str) -> bool {
        let same = |a: &str| canonical(a) == canonical(resource);
        match self {
            Audience::One(a) => same(a),
            Audience::Many(all) => all.iter().any(|a| same(a)),
        }
    }
}

/// A resource in the form it is compared in: no trailing slash, the scheme and host in lower case.
fn canonical(resource: &str) -> String {
    let r = resource.trim().trim_end_matches('/');
    match r.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
            let path = if path.is_empty() { String::new() } else { format!("/{path}") };
            format!("{}://{}{path}", scheme.to_ascii_lowercase(), host.to_ascii_lowercase())
        }
        None => r.to_string(),
    }
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    exp: u64,
    #[serde(default)]
    nbf: Option<u64>,
    sub: serde_json::Value,
    #[serde(default)]
    email: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    scope: String,
}

impl Verifier {
    /// A verifier that fetches the provider's keys in the background, now and from time to time.
    pub fn start(cfg: AccountsConfig) -> Verifier {
        let keys = Arc::new(RwLock::new(HashMap::new()));
        let (tx, rx) = channel();
        let fetcher = (cfg.issuer.clone(), keys.clone());
        let spawned = std::thread::Builder::new().name("accounts-keys".into()).spawn(move || fetch_loop(&fetcher.0, &fetcher.1, &rx));
        if let Err(e) = spawned {
            log::error!("accounts: couldn't start fetching the identity provider's keys ({e}): nobody can sign in");
        }
        Verifier { cfg, keys, refresh: Some(tx) }
    }

    /// A verifier with these keys only (tests, and tools that check a token offline).
    pub fn with_keys(cfg: AccountsConfig, keys: HashMap<String, Key>) -> Verifier {
        Verifier { cfg, keys: Arc::new(RwLock::new(keys)), refresh: None }
    }

    pub fn config(&self) -> &AccountsConfig {
        &self.cfg
    }

    /// Who access token `token` names, at `now` (seconds since 1970), or why it isn't valid here.
    pub fn verify(&self, token: &str, now: u64) -> Result<Account, String> {
        const BAD: &str = "that sign-in isn't valid here: sign in again";
        let mut parts = token.trim().split('.');
        let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return Err(BAD.into()) };
        let b64 = |part: &str| URL_SAFE_NO_PAD.decode(part).map_err(|_| BAD.to_string());
        let header: Header = serde_json::from_slice(&b64(h)?).map_err(|_| BAD.to_string())?;
        if header.alg != "RS256" || !(header.typ.is_empty() || header.typ.eq_ignore_ascii_case("at+jwt")) {
            return Err(BAD.into());
        }
        let key = {
            let keys = self.keys.read().unwrap_or_else(PoisonError::into_inner);
            if keys.is_empty() {
                self.ask_refresh();
                return Err(NO_KEYS.into());
            }
            let found = if header.kid.is_empty() && keys.len() == 1 { keys.values().next() } else { keys.get(&header.kid) };
            match found {
                Some(k) => k.clone(),
                None => {
                    drop(keys);
                    // A key the provider started signing with since the server fetched its keys.
                    self.ask_refresh();
                    return Err("this server doesn't know the key your sign-in was signed with yet: try again in a minute".into());
                }
            }
        };
        let signed = format!("{h}.{p}");
        ring::signature::RsaPublicKeyComponents { n: &key.n, e: &key.e }
            .verify(&ring::signature::RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &b64(s)?)
            .map_err(|_| BAD.to_string())?;
        let claims: Claims = serde_json::from_slice(&b64(p)?).map_err(|_| BAD.to_string())?;
        if claims.iss.trim_end_matches('/') != self.cfg.issuer || !claims.aud.has(&self.cfg.resource) {
            return Err("that sign-in is for another server: sign in again".into());
        }
        if claims.exp.saturating_add(LEEWAY) < now {
            return Err("your sign-in has expired: sign in again".into());
        }
        if claims.nbf.is_some_and(|nbf| nbf > now.saturating_add(LEEWAY)) {
            return Err(BAD.into());
        }
        if !self.cfg.scope.is_empty() && !claims.scope.split_whitespace().any(|s| s == self.cfg.scope) {
            return Err("that sign-in doesn't let you use this server: ask its operator".into());
        }
        let id = match claims.sub {
            serde_json::Value::String(s) => s,
            serde_json::Value::Number(n) => n.to_string(),
            _ => return Err(BAD.into()),
        };
        let clean = |s: &str, max: usize| s.trim().chars().filter(|c| !c.is_control()).take(max).collect::<String>();
        let (id, email) = (clean(&id, 200), clean(&claims.email, 254));
        if id.is_empty() {
            return Err(BAD.into());
        }
        let name = match clean(&claims.name, 64) {
            n if n.is_empty() => email.chars().take(64).collect(),
            n => n,
        };
        Ok(Account { id, email, name })
    }

    fn ask_refresh(&self) {
        if let Some(tx) = &self.refresh {
            let _ = tx.send(());
        }
    }
}

/// Fetch the keys now, then every [`REFRESH_EVERY`] or when asked (at most every
/// [`REFRESH_AT_MOST`]), until the verifier is gone.
fn fetch_loop(issuer: &str, keys: &RwLock<HashMap<String, Key>>, asked: &Receiver<()>) {
    loop {
        let fetched = Instant::now();
        match fetch_keys(issuer) {
            Ok(fresh) if !fresh.is_empty() => {
                log::info!("accounts: {} signing key(s) from {issuer}", fresh.len());
                *keys.write().unwrap_or_else(PoisonError::into_inner) = fresh;
            }
            Ok(_) => log::warn!("accounts: {issuer} publishes no RSA signing keys: nobody can sign in"),
            Err(e) => log::warn!("accounts: couldn't fetch the signing keys of {issuer}: {e}"),
        }
        let have = !keys.read().unwrap_or_else(PoisonError::into_inner).is_empty();
        // Without keys, try again soon; with them, at the next refresh or when a token asks.
        match asked.recv_timeout(if have { REFRESH_EVERY } else { REFRESH_AT_MOST }) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // Never more often than once a minute, however many tokens ask: one fetch answers them all.
        std::thread::sleep(REFRESH_AT_MOST.saturating_sub(fetched.elapsed()));
        while asked.try_recv().is_ok() {}
    }
}

/// The provider's RSA signing keys, by key id: its metadata names where they are (`jwks_uri`).
pub fn fetch_keys(issuer: &str) -> Result<HashMap<String, Key>, String> {
    #[derive(Deserialize)]
    struct Metadata {
        issuer: String,
        jwks_uri: String,
    }
    let meta: Metadata = http::get(&format!("{issuer}/.well-known/oauth-authorization-server"))?.json("the identity provider's metadata")?;
    if meta.issuer.trim_end_matches('/') != issuer {
        return Err(format!("its metadata names another issuer ({})", meta.issuer));
    }
    let jwks: serde_json::Value = http::get(&meta.jwks_uri)?.json("the identity provider's keys")?;
    Ok(parse_jwks(&jwks))
}

/// The RSA signature keys of a JWK set, by key id (others are skipped).
pub fn parse_jwks(jwks: &serde_json::Value) -> HashMap<String, Key> {
    let mut out = HashMap::new();
    for k in jwks.get("keys").and_then(|k| k.as_array()).into_iter().flatten() {
        let s = |name: &str| k.get(name).and_then(|v| v.as_str()).unwrap_or_default();
        if s("kty") != "RSA" || !(s("use").is_empty() || s("use") == "sig") || !(s("alg").is_empty() || s("alg") == "RS256") {
            continue;
        }
        let (Ok(n), Ok(e)) = (URL_SAFE_NO_PAD.decode(s("n")), URL_SAFE_NO_PAD.decode(s("e"))) else { continue };
        out.insert(s("kid").to_string(), Key { n, e });
    }
    out
}
