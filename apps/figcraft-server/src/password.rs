//! Sign-ins with an email address and a password (`accounts_password_base`): the app signs in at a
//! sign-in service (`POST {base}/auth/login/`) and presents the access token it gets, which the
//! server can't check by itself (the service signs it with a secret of its own). The server asks
//! the service who the token is (`GET {base}/auth/user/`) and keeps the answer a few minutes.
//!
//! The asking happens on the connection's own thread, before the hub looks at it
//! ([`PasswordVerifier::warm`], through the hub's account precheck), so the hub never waits for the
//! service: it only reads what was kept ([`PasswordVerifier::verify`]).
//!
//! A token is never logged or kept: only a hash of it, as the key of what the service answered.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use figcraft_collab::message::Account;
use figcraft_collab_net::http;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// How long who a token is stays known.
const KEEP: Duration = Duration::from_secs(300);
/// How long a token the service refused stays refused.
const KEEP_REFUSED: Duration = Duration::from_secs(60);
/// Tokens kept at most (each a hash and an account).
const MAX_KEPT: usize = 4096;
/// Questions to the service at once, all connections together; more wait for nothing and are told
/// to try again.
const MAX_ASKING: usize = 16;

/// What people are told when the token isn't one the service knows.
pub const BAD: &str = "that sign-in isn't valid here: sign in again";
/// What people are told when the service couldn't be asked.
pub const UNREACHABLE: &str = "this server can't check sign-ins right now (it couldn't reach its sign-in service): try again in a minute";

/// Where people sign in with a password, and how their accounts are named here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordConfig {
    /// The sign-in service's address, without a trailing slash (`https://auth.example.com`).
    pub base: String,
    /// Account ids are the service's own user ids, as the identity provider names the same people
    /// (it is the same service): signing in either way is the same account. Otherwise they are
    /// `auth:<id>`, so they can't be mistaken for the provider's.
    pub same_ids: bool,
}

/// What the service answered about a token (who it is, or why not) and when, by the token's hash.
type Kept = HashMap<[u8; 32], (Result<Account, String>, Instant)>;

/// Checks password sign-in tokens with the sign-in service, keeping the answers a few minutes.
#[derive(Clone)]
pub struct PasswordVerifier {
    cfg: PasswordConfig,
    kept: Arc<Mutex<Kept>>,
    asking: Arc<AtomicUsize>,
}

impl std::fmt::Debug for PasswordVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasswordVerifier").field("cfg", &self.cfg).finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct User {
    #[serde(alias = "id")]
    pk: serde_json::Value,
    #[serde(default)]
    email: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    first_name: String,
    #[serde(default)]
    last_name: String,
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.trim().as_bytes()).into()
}

impl PasswordVerifier {
    pub fn new(cfg: PasswordConfig) -> PasswordVerifier {
        PasswordVerifier { cfg, kept: Arc::default(), asking: Arc::default() }
    }

    pub fn config(&self) -> &PasswordConfig {
        &self.cfg
    }

    /// Who `token` is, as last asked ([`warm`](Self::warm)); never asks the service itself.
    pub fn verify(&self, token: &str) -> Result<Account, String> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        match kept.get(&hash(token)) {
            Some((answer, at)) if at.elapsed() < if answer.is_ok() { KEEP } else { KEEP_REFUSED } => answer.clone(),
            _ => Err(UNREACHABLE.into()),
        }
    }

    /// Ask the service who `token` is, unless that is known already; waits for it (call it off the
    /// hub's thread).
    pub fn warm(&self, token: &str) {
        let key = hash(token);
        {
            let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((answer, at)) = kept.get(&key)
                && at.elapsed() < if answer.is_ok() { KEEP } else { KEEP_REFUSED }
            {
                return;
            }
        }
        if self.asking.fetch_add(1, Ordering::SeqCst) >= MAX_ASKING {
            self.asking.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let answer = self.ask(token);
        self.asking.fetch_sub(1, Ordering::SeqCst);
        let Some(answer) = answer else { return };
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= MAX_KEPT {
            kept.retain(|_, (a, at)| at.elapsed() < if a.is_ok() { KEEP } else { KEEP_REFUSED });
            if kept.len() >= MAX_KEPT {
                kept.clear();
            }
        }
        kept.insert(key, (answer, Instant::now()));
    }

    /// What the service says of `token`: who it is, that it doesn't know it, or nothing (it couldn't
    /// be asked: not kept, so the next connection asks again).
    fn ask(&self, token: &str) -> Option<Result<Account, String>> {
        let token = token.trim();
        if token.is_empty() || token.chars().any(|c| c.is_control() || c.is_whitespace()) || token.len() > 4096 {
            return Some(Err(BAD.into()));
        }
        let bearer = format!("Bearer {token}");
        let r = match http::send("GET", &format!("{}/auth/user/", self.cfg.base), &[("Authorization", &bearer)], None) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("accounts: couldn't ask {} who a sign-in is: {e}", self.cfg.base);
                return None;
            }
        };
        match r.status {
            200 => Some(self.account(&r.body)),
            401 | 403 => Some(Err(BAD.into())),
            s => {
                log::warn!("accounts: {} answered {s} asked who a sign-in is", self.cfg.base);
                None
            }
        }
    }

    /// The account the service's answer `body` names.
    fn account(&self, body: &[u8]) -> Result<Account, String> {
        let u: User = serde_json::from_slice(body).map_err(|_| BAD.to_string())?;
        let id = match u.pk {
            serde_json::Value::String(s) => s,
            serde_json::Value::Number(n) => n.to_string(),
            _ => return Err(BAD.into()),
        };
        let clean = |s: &str, max: usize| s.trim().chars().filter(|c| !c.is_control()).take(max).collect::<String>();
        let id = clean(&id, 180);
        let email = clean(&u.email, 254).to_lowercase();
        if id.is_empty() || email.is_empty() {
            return Err("your account at the sign-in service has no email address: ask its administrator".into());
        }
        let full = format!("{} {}", u.first_name.trim(), u.last_name.trim());
        let name = match clean(&full, 64) {
            n if !n.is_empty() => n,
            _ if !u.username.trim().is_empty() && !u.username.contains('@') => clean(&u.username, 64),
            _ => email.chars().take(64).collect(),
        };
        let id = if self.cfg.same_ids { id } else { format!("auth:{id}") };
        Ok(Account { id, email, name })
    }
}

/// Whether `token` looks like one of the identity provider's (an RS256 JWT): those are checked with
/// its keys, others with the sign-in service.
pub fn is_provider_token(token: &str) -> bool {
    use base64::Engine as _;
    #[derive(Deserialize)]
    struct Header {
        alg: String,
    }
    token
        .trim()
        .split('.')
        .next()
        .and_then(|h| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(h).ok())
        .and_then(|h| serde_json::from_slice::<Header>(&h).ok())
        .is_some_and(|h| h.alg == "RS256")
}
