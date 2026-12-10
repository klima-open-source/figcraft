//! Accounts for people outside the organization's workspace domains (`accounts_provision_key`): when
//! someone is invited to an organization (or made one's owner) by an address the sign-in service
//! doesn't know, the server makes them an account there, so they can choose a password and sign in
//! with it. It asks the service's users API with an API key of its own:
//!
//! - `GET {base}/permissions/users/exists/?query=<email>` → `{"exists": bool, …}`; known: nothing to do.
//! - `POST {base}/permissions/users/` with `{username, email, first_name, last_name, roles,
//!   owner_permissions: [], send_email: false}` → 201. No password is set or sent: the person
//!   chooses theirs on the service's own page (`{base}/accounts/password/reset/`), which the
//!   invitation mail names.
//!
//! Making an account never holds up a request: it is queued for a thread of its own. A queue that
//! is full, or an account that invited too many lately, drops it (logged); the invitation stands.
//! A network error or a 5xx answer is tried again a few times; any other answer is final. The logs
//! name only the address's domain, never the address or the key.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

use figcraft_collab::message::Account;
use figcraft_collab_net::http;
use serde_json::json;

/// Accounts one person may have the server make in the last hour.
pub const PER_ACCOUNT_HOUR: usize = 30;
/// Addresses waiting to get an account, everyone together.
const QUEUE: usize = 256;
const HOUR: Duration = Duration::from_secs(3600);
/// Tries for one address when the service can't be reached or fails on its side.
const TRIES: u32 = 3;

/// What the operator set (checked by [`crate::config::Config::provision`]).
#[derive(Clone, PartialEq)]
pub struct ProvisionConfig {
    /// The sign-in service's address, without a trailing slash.
    pub base: String,
    /// The API key the service gave the server.
    pub key: String,
    /// The roles (the service's groups) a new account gets.
    pub roles: Vec<String>,
    /// Domains whose people sign in another way (`unergy.io`): never given an account here.
    pub workspace_domains: Vec<String>,
    /// How long to wait before trying an address again (doubled each time).
    pub retry_after: Duration,
}

impl std::fmt::Debug for ProvisionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvisionConfig")
            .field("base", &self.base)
            .field("key", &if self.key.is_empty() { "" } else { "(hidden)" })
            .field("roles", &self.roles)
            .field("workspace_domains", &self.workspace_domains)
            .finish_non_exhaustive()
    }
}

impl ProvisionConfig {
    /// Whether `email` is in one of the workspace domains (its people sign in another way).
    pub fn in_workspace(&self, email: &str) -> bool {
        self.workspace_domains.contains(&domain(email).to_ascii_lowercase())
    }
}

/// What became of one address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The service made the account.
    Created,
    /// The service knew the address already.
    Exists,
    /// The service refused, or couldn't be reached after every try.
    Failed,
}

/// Queues addresses and makes their accounts on a thread of its own.
pub struct Provisioner {
    cfg: ProvisionConfig,
    queue: SyncSender<String>,
    /// When each account's recent requests were queued.
    sent: HashMap<String, VecDeque<Instant>>,
}

impl std::fmt::Debug for Provisioner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provisioner").field("cfg", &self.cfg).finish_non_exhaustive()
    }
}

impl Provisioner {
    /// Start the thread that makes the accounts; `done` hears what became of each address (tests).
    pub fn start(cfg: ProvisionConfig, done: Option<std::sync::mpsc::Sender<(String, Outcome)>>) -> Provisioner {
        let (queue, emails) = sync_channel::<String>(QUEUE);
        let worker = cfg.clone();
        let spawned = std::thread::Builder::new().name("provision".into()).spawn(move || {
            for email in emails {
                let outcome = provision(&worker, &email);
                if let Some(d) = &done {
                    let _ = d.send((email, outcome));
                }
            }
        });
        if let Err(e) = spawned {
            log::warn!("accounts: can't start the thread that makes accounts ({e}); none will be made");
        }
        Provisioner { cfg, queue, sent: HashMap::new() }
    }

    pub fn config(&self) -> &ProvisionConfig {
        &self.cfg
    }

    /// Make `email` an account at the sign-in service, asked by `by` at `now`, unless its domain is
    /// a workspace's. Never waits: an address that can't be queued is dropped and logged.
    pub fn request(&mut self, by: &Account, email: &str, now: Instant) {
        let email = email.trim().to_lowercase();
        if email.is_empty() || self.cfg.in_workspace(&email) {
            return;
        }
        let recent = self.sent.entry(by.id.clone()).or_default();
        while recent.front().is_some_and(|t| now.duration_since(*t) >= HOUR) {
            recent.pop_front();
        }
        if recent.len() >= PER_ACCOUNT_HOUR {
            log::info!("event=account_provision_dropped account={} reason=too_many", by.id);
            return;
        }
        match self.queue.try_send(email) {
            Ok(()) => recent.push_back(now),
            Err(TrySendError::Full(_)) => log::warn!("event=account_provision_dropped account={} reason=queue_full", by.id),
            Err(TrySendError::Disconnected(_)) => log::warn!("event=account_provision_dropped account={} reason=no_worker", by.id),
        }
    }
}

/// The part of an address after `@`, which is all the logs name.
fn domain(email: &str) -> &str {
    email.rsplit_once('@').map_or("?", |(_, d)| d)
}

/// One answer from the service, or a reason to try again.
enum Try {
    Answer(http::Response),
    Again(String),
}

fn call(cfg: &ProvisionConfig, method: &str, url: &str, body: Option<&serde_json::Value>) -> Try {
    match http::send(method, url, &[("X-API-Key", &cfg.key)], body) {
        Ok(r) if r.status >= 500 => Try::Again(format!("it answered {}", r.status)),
        Ok(r) => Try::Answer(r),
        Err(e) => Try::Again(e),
    }
}

/// `call`, tried again after network errors and 5xx answers.
fn call_tried(cfg: &ProvisionConfig, method: &str, url: &str, body: Option<&serde_json::Value>) -> Result<http::Response, String> {
    let mut wait = cfg.retry_after;
    let mut last = String::new();
    for attempt in 1..=TRIES {
        match call(cfg, method, url, body) {
            Try::Answer(r) => return Ok(r),
            Try::Again(why) => last = why,
        }
        if attempt < TRIES {
            std::thread::sleep(wait);
            wait = wait.saturating_mul(2);
        }
    }
    Err(last)
}

/// Make `email` an account at the service, unless it has one.
pub fn provision(cfg: &ProvisionConfig, email: &str) -> Outcome {
    let at = domain(email).to_string();
    let exists_url = format!("{}/permissions/users/exists/?query={}", cfg.base, http::encode(email));
    match call_tried(cfg, "GET", &exists_url, None) {
        Ok(r) if r.status == 200 => {
            let known = serde_json::from_slice::<serde_json::Value>(&r.body).ok().and_then(|v| v.get("exists").and_then(serde_json::Value::as_bool));
            if known == Some(true) {
                log::info!("event=account_exists to_domain={at}");
                return Outcome::Exists;
            }
        }
        Ok(r) => {
            log::warn!(
                "event=account_provision_failed to_domain={at} reason=\"the users API answered {} asked whether the address is known\"",
                r.status
            );
            return Outcome::Failed;
        }
        Err(e) => {
            log::warn!("event=account_provision_failed to_domain={at} reason={e:?}");
            return Outcome::Failed;
        }
    }
    let local = email.split('@').next().unwrap_or(email);
    let first = local.split(['.', '_', '-', '+']).find(|p| !p.is_empty()).unwrap_or(local);
    let first_name: String = first.chars().take(1).flat_map(char::to_uppercase).chain(first.chars().skip(1)).take(150).collect();
    let create_url = format!("{}/permissions/users/", cfg.base);
    // The address is the user name; one taken by someone else gets a short suffix.
    let mut username = email.chars().take(150).collect::<String>();
    for round in 0..2 {
        let body = json!({
            "username": username,
            "email": email,
            "first_name": first_name,
            "last_name": "",
            "roles": cfg.roles,
            "owner_permissions": [],
            "send_email": false,
        });
        let r = match call_tried(cfg, "POST", &create_url, Some(&body)) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("event=account_provision_failed to_domain={at} reason={e:?}");
                return Outcome::Failed;
            }
        };
        match r.status {
            200 | 201 => {
                log::info!("event=account_provisioned to_domain={at}");
                return Outcome::Created;
            }
            400 => {
                let said = String::from_utf8_lossy(&r.body).to_lowercase();
                if said.contains("email") && (said.contains("exist") || said.contains("taken")) {
                    log::info!("event=account_exists to_domain={at}");
                    return Outcome::Exists;
                }
                if round == 0 && said.contains("username") {
                    let tag = figcraft_collab_net::token::random().map_or_else(|_| "k".to_string(), |n| format!("{:06x}", n & 0xff_ffff));
                    username = format!("{}-{tag}", local.chars().take(140).collect::<String>());
                    continue;
                }
                log::warn!("event=account_provision_failed to_domain={at} reason=\"the users API refused the new account (400)\"");
                return Outcome::Failed;
            }
            s => {
                log::warn!("event=account_provision_failed to_domain={at} reason=\"the users API answered {s}\"");
                return Outcome::Failed;
            }
        }
    }
    Outcome::Failed
}
