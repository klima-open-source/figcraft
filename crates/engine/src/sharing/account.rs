//! Accounts (milestone M9): signing in to a server with the identity provider it names, so the
//! server knows who you are. A file you publish signed in is yours on that server: it is listed
//! and managed from any computer you sign in on, without owner tokens.
//!
//! `account.signIn` asks the server where people sign in, opens the provider's page in the browser
//! and waits for the person; `account.status` says who you are on each server (no network);
//! `account.files` lists the files you own on a server; `account.signOut` forgets the sign-in.
//!
//! What is kept: per server, with the preferences on this computer ([`Prefs::accounts`](crate::Prefs)),
//! who you are, the provider, the app's client id there and the refresh token (a password: never
//! logged, never in a command's result; `Debug` leaves it out). Access tokens live in memory only
//! and are renewed with the refresh token when they are about to expire.

use std::collections::BTreeMap;

use base64::Engine as _;

use figcraft_collab::message::{Accounts, Admin, AdminReply, FileInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::live::{NetReply, NetRequest, PasswordGrant, Tokens};
use crate::params::string;
use crate::{EngineError, Result, Session, bad, spec};

/// Most servers a computer keeps sign-ins for.
pub const MAX_ACCOUNTS: usize = 50;

/// An access token is renewed this long before it expires (seconds).
const RENEW_BEFORE: u64 = 60;

/// Who you are on a server, as recorded on this computer.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SignedIn {
    /// The server (`wss://host/`, never with a key).
    pub server: String,
    /// Where you signed in, and what for.
    pub issuer: String,
    pub resource: String,
    /// The app's client id at the provider.
    pub client_id: String,
    /// The provider's refresh token (empty: none; signing in again is the only way).
    pub refresh: String,
    /// Who you are: the provider's id for you, your email address and name.
    pub id: String,
    pub email: String,
    pub name: String,
    /// When you signed in (seconds since 1970).
    pub since: u64,
    /// How you signed in: empty with the identity provider (`issuer`), [`PASSWORD`] with an email
    /// address and a password at the sign-in service `issuer` then names.
    pub how: String,
}

/// [`SignedIn::how`] for a sign-in with an email address and a password.
pub const PASSWORD: &str = "password";

/// A user name whose password the system's credential store keeps for `server` (the password is
/// never in the preferences: see [`keychain`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RememberedLogin {
    pub server: String,
    pub login: String,
}

/// The system's credential store (the macOS Keychain, Windows Credential Manager, the Secret
/// Service on Linux): the app sets it as `keyring_core`'s default store at start. Without one (the
/// CLI, tests, the web), nothing is kept and the answer says why.
mod keychain {
    /// The item's name in the store: what people see in Keychain Access or Credential Manager.
    fn service(server: &str) -> String {
        let host = server.split("://").nth(1).unwrap_or(server).trim_end_matches('/');
        format!("Kligma ({host})")
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn entry(server: &str, login: &str) -> Result<keyring_core::Entry, String> {
        keyring_core::Entry::new(&service(server), login).map_err(|e| match e {
            keyring_core::Error::NoDefaultStore => "this computer has no password store Kligma can use".to_string(),
            e => format!("the password store refused it: {e}"),
        })
    }

    /// Keep `password` for `login` on `server`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save(server: &str, login: &str, password: &str) -> Result<(), String> {
        entry(server, login)?.set_password(password).map_err(|e| format!("the password store refused it: {e}"))
    }

    /// The password kept for `login` on `server`, if any.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(server: &str, login: &str) -> Option<String> {
        entry(server, login).ok()?.get_password().ok().filter(|p| !p.is_empty())
    }

    /// Forget the password kept for `login` on `server` (none kept: nothing to do).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn forget(server: &str, login: &str) {
        if let Ok(e) = entry(server, login) {
            match e.delete_credential() {
                Ok(()) | Err(keyring_core::Error::NoEntry) => {}
                Err(why) => log::warn!("account: couldn't remove a kept password: {why}"),
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn save(_: &str, _: &str, _: &str) -> Result<(), String> {
        let _ = service;
        Err("the browser version can't keep passwords".into())
    }
    #[cfg(target_arch = "wasm32")]
    pub fn load(_: &str, _: &str) -> Option<String> {
        None
    }
    #[cfg(target_arch = "wasm32")]
    pub fn forget(_: &str, _: &str) {}
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedIn").field("server", &self.server).field("issuer", &self.issuer).field("email", &self.email).finish_non_exhaustive()
    }
}

impl SignedIn {
    fn json(&self) -> Value {
        let how = if self.how == PASSWORD { PASSWORD } else { "provider" };
        json!({"server": self.server, "issuer": self.issuer, "id": self.id, "email": self.email, "name": self.name, "since": self.since, "how": how})
    }
}

/// Access tokens in memory, by server: the token and when it expires (seconds since 1970).
#[derive(Default)]
pub struct AccessTokens(BTreeMap<String, (String, u64)>);

impl std::fmt::Debug for AccessTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

fn now() -> u64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The server a command is about: `server` given, else the one in Preferences.
pub(crate) fn server_param(cmd: &str, s: &Session, p: &Value) -> Result<String> {
    let server = string(p, "server").unwrap_or_else(|| s.prefs.publish_server.clone());
    let server = server.trim().to_string();
    if server.is_empty() {
        return Err(bad(cmd, "no server: give `server`, or set one in Preferences ▸ Server for online sharing"));
    }
    if server.contains("key=") {
        return Err(bad(cmd, "sign in to a server by its address alone (`wss://host/`), without its key"));
    }
    Ok(server)
}

impl Session {
    /// Who you are on `server`, when signed in there on this computer.
    pub fn signed_in(&self, server: &str) -> Option<&SignedIn> {
        self.prefs.accounts.iter().find(|a| a.server == server.trim())
    }

    fn keep_sign_in(&mut self, record: SignedIn) {
        self.prefs.accounts.retain(|a| a.server != record.server);
        self.prefs.accounts.insert(0, record);
        self.prefs.accounts.truncate(MAX_ACCOUNTS);
        self.prefs_unsaved = true;
        self.use_account_name();
    }

    /// The name of the account you are signed in with on the server in Preferences (its email
    /// address when the provider gave no name): the name your work is signed with and others see you
    /// as. None when you aren't signed in there.
    pub fn account_name(&self) -> Option<String> {
        let a = self.signed_in(&self.prefs.publish_server)?;
        let name = if a.name.trim().is_empty() { a.email.trim() } else { a.name.trim() };
        let name: String = name.chars().filter(|c| !c.is_control()).take(crate::live::MAX_NAME).collect();
        (!name.is_empty()).then_some(name)
    }

    /// Sign work with the account's name ([`Session::account_name`]) while you are signed in: it
    /// replaces the name from Preferences, and the live sessions you are in show it at once. Called
    /// on signing in and when the app starts. Nothing changes when you aren't signed in.
    pub fn use_account_name(&mut self) {
        let Some(name) = self.account_name() else { return };
        if self.prefs.user_name == name {
            return;
        }
        let was_default = crate::cmd::comment::user_name(self) == crate::cmd::comment::DEFAULT_AUTHOR;
        self.prefs.user_name = name;
        self.prefs.was_default_name |= was_default;
        self.prefs_unsaved = true;
        self.live_rename();
    }

    /// The user name whose password is kept for `server`, if any.
    pub fn remembered_login(&self, server: &str) -> Option<&str> {
        self.prefs.remembered_logins.iter().find(|r| r.server == server.trim()).map(|r| r.login.as_str())
    }

    fn remember_login(&mut self, server: &str, login: &str) {
        self.prefs.remembered_logins.retain(|r| r.server != server);
        self.prefs.remembered_logins.insert(0, RememberedLogin { server: server.to_string(), login: login.to_string() });
        self.prefs.remembered_logins.truncate(MAX_ACCOUNTS);
        self.prefs_unsaved = true;
    }

    /// Forget the password kept for `server` (and which user name it was for).
    fn forget_login(&mut self, server: &str) -> bool {
        let Some(login) = self.remembered_login(server).map(str::to_string) else { return false };
        keychain::forget(server, &login);
        self.prefs.remembered_logins.retain(|r| r.server != server);
        self.prefs_unsaved = true;
        true
    }

    fn forget_sign_in(&mut self, server: &str) {
        self.prefs.accounts.retain(|a| a.server != server);
        self.access_tokens.0.remove(server);
        self.prefs_unsaved = true;
    }

    /// A valid access token for `server`: the one in memory, else a new one from the refresh token.
    /// Signed out there (or the provider no longer takes the refresh token): why.
    fn access_token(&mut self, cmd: &str, server: &str) -> Result<String> {
        let t = now();
        if let Some((token, expires)) = self.access_tokens.0.get(server)
            && *expires > t + RENEW_BEFORE
        {
            return Ok(token.clone());
        }
        let Some(record) = self.signed_in(server).cloned() else {
            return Err(bad(cmd, format!("you aren't signed in to {server}: sign in first (account.signIn)")));
        };
        if record.refresh.is_empty() {
            self.forget_sign_in(server);
            return Err(bad(cmd, "your sign-in has expired: sign in again (account.signIn)"));
        }
        let req = if record.how == PASSWORD {
            NetRequest::PasswordToken { service: record.issuer.clone(), grant: PasswordGrant::Refresh { refresh: record.refresh.clone() } }
        } else {
            NetRequest::Refresh {
                issuer: record.issuer.clone(),
                resource: record.resource.clone(),
                client_id: record.client_id.clone(),
                refresh: record.refresh.clone(),
            }
        };
        let tokens = match self.net(req)?.0 {
            NetReply::Tokens(Ok(t)) => t,
            NetReply::Tokens(Err(why)) => {
                // A refresh token the provider no longer takes is gone for good.
                self.forget_sign_in(server);
                return Err(EngineError::Other(format!("couldn't renew your sign-in to {server} ({why}): sign in again")));
            }
            _ => return Err(EngineError::Other("the sign-in provider gave no answer".into())),
        };
        self.renewed(server, &tokens);
        Ok(tokens.access)
    }

    /// Act as the account whose access token at the sign-in service is `token`, on `server`, for the
    /// next `secs` seconds: for a host that signs people in itself and runs a session of its own for
    /// them (the server's remote MCP), so the session's organization and project commands go as
    /// that person. Nothing is saved, and no sign-in is recorded.
    pub fn act_as(&mut self, server: &str, token: &str, secs: u64) {
        self.access_tokens.0.insert(server.trim().to_string(), (token.to_string(), now().saturating_add(secs)));
    }

    /// A valid access token for `server`, for command `cmd` (see [`Session::access_token`]).
    pub(crate) fn account_access(&mut self, cmd: &str, server: &str) -> Result<String> {
        self.access_token(cmd, server)
    }

    /// Keep `tokens` for `server`: the access token in memory, the new refresh token (they rotate).
    fn renewed(&mut self, server: &str, tokens: &Tokens) {
        self.access_tokens.0.insert(server.to_string(), (tokens.access.clone(), now() + tokens.expires_in.max(1)));
        if let Some(r) = self.prefs.accounts.iter_mut().find(|a| a.server == server)
            && !tokens.refresh.is_empty()
            && r.refresh != tokens.refresh
        {
            r.refresh.clone_from(&tokens.refresh);
            self.prefs_unsaved = true;
        }
    }
}

/// Open an account connection to `server` (with `token`, or none to ask where people sign in).
pub(crate) fn ask(s: &mut Session, server: &str, token: &str, req: Option<Admin>) -> Result<(Accounts, Option<AdminReply>)> {
    match s.net(NetRequest::Account { server: server.to_string(), token: token.to_string(), req })?.0 {
        NetReply::Account(r) => r.map_err(EngineError::Other),
        _ => Err(EngineError::Other("the server gave no answer".into())),
    }
}

fn sign_in(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.signIn";
    let server = server_param(CMD, s, p)?;
    let (info, _) = ask(s, &server, "", None)?;
    if info.issuer.is_empty() {
        return Err(bad(CMD, format!("{server} signs people in with an email address and a password: use account.signInPassword")));
    }
    // One registration per provider serves every server that uses it.
    let client_id = s.prefs.accounts.iter().find(|a| a.issuer == info.issuer).map(|a| a.client_id.clone()).unwrap_or_default();
    let tokens = match s.net(NetRequest::SignIn { issuer: info.issuer.clone(), resource: info.resource.clone(), client_id })?.0 {
        NetReply::Tokens(r) => r.map_err(EngineError::Other)?,
        _ => return Err(EngineError::Other("the sign-in provider gave no answer".into())),
    };
    let (checked, _) = ask(s, &server, &tokens.access, None)?;
    let me = checked.me.ok_or_else(|| EngineError::Other(format!("{server} didn't take the sign-in")))?;
    let record = SignedIn {
        server: server.clone(),
        issuer: info.issuer,
        resource: info.resource,
        client_id: tokens.client_id.clone(),
        refresh: tokens.refresh.clone(),
        id: me.id,
        email: me.email,
        name: me.name,
        since: now(),
        how: String::new(),
    };
    let out = json!({"signedIn": true, "account": record.json()});
    s.keep_sign_in(record);
    s.renewed(&server, &tokens);
    Ok(out)
}

/// The ways `server` signs people in (asks it).
fn methods(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.methods";
    let server = server_param(CMD, s, p)?;
    let (info, _) = ask(s, &server, "", None)?;
    let choose = (!info.password.is_empty()).then(|| choose_password_page(&info.password));
    Ok(json!({
        "server": server,
        "provider": !info.issuer.is_empty(),
        "issuer": info.issuer,
        "password": !info.password.is_empty(),
        "passwordService": info.password,
        "choosePassword": choose,
        "remembered": remembered_json(s, &server),
    }))
}

/// The user name kept for `server` and whether its password is still in the store, or null.
fn remembered_json(s: &Session, server: &str) -> Value {
    match s.remembered_login(server) {
        Some(login) => json!({"login": login, "password": keychain::load(server, login).is_some()}),
        None => Value::Null,
    }
}

/// Where someone chooses (or resets) their password at sign-in service `service`.
pub fn choose_password_page(service: &str) -> String {
    format!("{}/accounts/password/reset/", service.trim().trim_end_matches('/'))
}

fn sign_in_password(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.signInPassword";
    let server = server_param(CMD, s, p)?;
    let login = string(p, "email").or_else(|| string(p, "login")).map(|l| l.trim().to_string()).unwrap_or_default();
    let remember = p.get("remember").and_then(Value::as_bool);
    let typed = p.get("password").and_then(Value::as_str).unwrap_or_default().to_string();
    // No password given: the one kept for this user name, when there is one.
    let saved = typed.is_empty() && s.remembered_login(&server) == Some(login.as_str());
    let password = if saved { keychain::load(&server, &login).unwrap_or_default() } else { typed };
    if login.is_empty() || password.is_empty() {
        return Err(bad(CMD, "give `login` (your user name) and `password`"));
    }
    let (info, _) = ask(s, &server, "", None)?;
    if info.password.is_empty() {
        return Err(bad(CMD, format!("{server} doesn't sign people in with an email address and a password: use account.signIn")));
    }
    let service = info.password.clone();
    let req =
        NetRequest::PasswordToken { service: service.clone(), grant: PasswordGrant::SignIn { login: login.clone(), password: password.clone() } };
    let tokens = match s.net(req)?.0 {
        // The service's answer (a wrong password, too many tries) is not a malformed call: say only it.
        NetReply::Tokens(r) => r.map_err(EngineError::Other)?,
        _ => return Err(EngineError::Other("the sign-in service gave no answer".into())),
    };
    let (checked, _) = ask(s, &server, &tokens.access, None)?;
    let me = checked.me.ok_or_else(|| EngineError::Other(format!("{server} didn't take the sign-in")))?;
    let record = SignedIn {
        server: server.clone(),
        issuer: service,
        resource: String::new(),
        client_id: String::new(),
        refresh: tokens.refresh.clone(),
        id: me.id,
        email: me.email,
        name: me.name,
        since: now(),
        how: PASSWORD.into(),
    };
    let mut out = json!({"signedIn": true, "account": record.json(), "usedSavedPassword": saved});
    s.keep_sign_in(record);
    s.renewed(&server, &tokens);
    match remember {
        Some(true) => match keychain::save(&server, &login, &password) {
            Ok(()) => {
                if s.remembered_login(&server).is_some_and(|l| l != login) {
                    s.forget_login(&server);
                }
                s.remember_login(&server, &login);
                out["remembered"] = json!(true);
            }
            Err(why) => {
                out["remembered"] = json!(false);
                out["notRemembered"] = json!(why);
            }
        },
        Some(false) => {
            s.forget_login(&server);
            out["remembered"] = json!(false);
        }
        None => out["remembered"] = json!(s.remembered_login(&server) == Some(login.as_str())),
    }
    Ok(out)
}

fn status(s: &mut Session, p: &Value) -> Result<Value> {
    let all: Vec<Value> = s.prefs.accounts.iter().map(SignedIn::json).collect();
    let server = string(p, "server").unwrap_or_else(|| s.prefs.publish_server.clone());
    let here = s.signed_in(&server).map(SignedIn::json);
    Ok(json!({"server": server.trim(), "signedIn": here.is_some(), "account": here, "accounts": all}))
}

fn forget_password(s: &mut Session, p: &Value) -> Result<Value> {
    let server = server_param("account.forgetPassword", s, p)?;
    let forgot = s.forget_login(&server);
    Ok(json!({"server": server, "forgot": forgot}))
}

fn sign_out(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.signOut";
    let server = server_param(CMD, s, p)?;
    let Some(record) = s.signed_in(&server).cloned() else { return Ok(json!({"signedIn": false, "server": server, "wasSignedIn": false})) };
    // Best effort: the provider forgets the refresh token; unreachable, it expires by itself.
    let revoked = if record.refresh.is_empty() {
        true
    } else if record.how == PASSWORD {
        // The sign-in service has no way to forget a refresh token: it expires by itself.
        false
    } else {
        let req = NetRequest::Revoke { issuer: record.issuer.clone(), client_id: record.client_id.clone(), refresh: record.refresh.clone() };
        match s.net(req) {
            Ok((NetReply::Revoked(Ok(())), _)) => true,
            Err(EngineError::Waiting) => return Err(EngineError::Waiting),
            _ => false,
        }
    };
    s.forget_sign_in(&server);
    Ok(json!({"signedIn": false, "server": server, "wasSignedIn": true, "revoked": revoked}))
}

fn file_json(f: &FileInfo) -> Value {
    json!({"file": f.id, "name": f.name, "created": f.created, "updated": f.updated, "people": f.people, "bytes": f.bytes})
}

fn files(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.files";
    let server = server_param(CMD, s, p)?;
    let token = s.access_token(CMD, &server)?;
    match ask(s, &server, &token, Some(Admin::Mine))?.1 {
        Some(AdminReply::Mine(files)) => Ok(json!({"server": server, "files": files.iter().map(file_json).collect::<Vec<_>>()})),
        Some(AdminReply::Failed { reason }) => Err(EngineError::Other(reason)),
        _ => Err(EngineError::Other(format!("{server} didn't list your files (update the server)"))),
    }
}

/// The side of the picture `account.setPhoto` keeps, in pixels.
pub const PHOTO_SIDE: u32 = 128;
/// The largest picture file `account.setPhoto` reads.
const MAX_PHOTO_FILE: u64 = 32 << 20;

/// Set your picture from an image file (`path`) or its bytes (`data`, base64), or take it away
/// (`clear`). The middle square of the image is kept, [`PHOTO_SIDE`] pixels wide.
fn set_photo(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.setPhoto";
    if p.get("clear").and_then(Value::as_bool) == Some(true) {
        s.prefs.profile_photo.clear();
        s.prefs_unsaved = true;
        return Ok(json!({"photo": false}));
    }
    let bytes = match (string(p, "path"), string(p, "data")) {
        (Some(path), _) => crate::file_access::read_capped(&path, MAX_PHOTO_FILE)?,
        (None, Some(data)) => base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|_| bad(CMD, "`data` isn't base64"))?,
        (None, None) => return Err(bad(CMD, "give `path` (an image file) or `data` (its bytes, base64), or `clear: true`")),
    };
    let png = figcraft_render::images::square_png(&bytes, PHOTO_SIDE)
        .ok_or_else(|| bad(CMD, "that isn't an image Kligma can read (PNG, JPEG, WebP, GIF…)"))?;
    s.prefs.profile_photo = base64::engine::general_purpose::STANDARD.encode(png);
    s.prefs_unsaved = true;
    Ok(json!({"photo": true, "side": PHOTO_SIDE}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "account.setPhoto",
            "Set profile photo",
            "{path? (an image file) | data? (its bytes, base64) | clear? true} → {photo (whether one is set), side?}: your picture on this computer, the middle square of the image at 128 × 128; clear takes it away (your initials show)",
            false,
            set_photo
        ),
        spec!(
            "account.signIn",
            "Sign in",
            "{server? (`wss://host/`; default: the server in Preferences)} → {signedIn: true, account: {server, issuer, id, email, name, since}}: asks the server where people sign in, opens that provider's page in the browser and waits for you to finish there (up to 5 minutes). Files you publish to the server while signed in are yours there (`account.files`)",
            false,
            sign_in
        ),
        spec!(
            "account.methods",
            "Ways to sign in",
            "{server? (default: the server in Preferences)} → {server, provider (signs in with its identity provider: account.signIn), issuer, password (signs in with an email address and a password: account.signInPassword), passwordService (where), choosePassword (the page where someone chooses or resets their password, or null), remembered ({login, password (whether it is still kept)} or null: the user name kept with `remember`)}: asks the server",
            false,
            methods
        ),
        spec!(
            "account.signInPassword",
            "Sign in with user name and password",
            "{server? (default: the server in Preferences), login (your user name), email? (the same as login, for older callers), password? (left out: the one kept for this user name), remember? (true: keep the password in this computer's password store — Keychain, Credential Manager, the Secret Service — for the next sign-in; false: forget it; left out: as it was)} → {signedIn: true, account: {server, issuer, id, email, name, since, how}, usedSavedPassword, remembered (whether a password is kept now), notRemembered? (why it couldn't be kept)}: signs in at the sign-in service the server names (the password goes there only, never to the server, and is in no result or log). The first time, choose your password on the page `account.methods` gives as choosePassword",
            false,
            sign_in_password
        ),
        spec!(
            "account.forgetPassword",
            "Forget saved password",
            "{server? (default: the server in Preferences)} → {server, forgot (whether one was kept)}: removes the password kept for the next sign-in from this computer's password store",
            false,
            forget_password
        ),
        spec!(
            "account.status",
            "Account status",
            "{server? (default: the server in Preferences)} → {server, signedIn, account: {server, issuer, id, email, name, since} or null, accounts: [the same, for every server you are signed in to on this computer]}: no network",
            false,
            status
        ),
        spec!(
            "account.signOut",
            "Sign out",
            "{server? (default: the server in Preferences)} → {signedIn: false, server, wasSignedIn, revoked (the provider was told; false when it couldn't be reached: the sign-in then expires by itself)}: forgets the sign-in on this computer",
            false,
            sign_out
        ),
        spec!(
            "account.files",
            "Your files on the server",
            "{server? (default: the server in Preferences)} → {server, files: [{file, name, created, updated (seconds since 1970), people (in it now), bytes}]}: the files you published to the server signed in, most recently changed first (from any computer you signed in on)",
            false,
            files
        ),
    ]
}
