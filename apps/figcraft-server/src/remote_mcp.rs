//! The remote MCP server: AI assistants on the web (a custom connector given `mcp_url`) design in
//! the files people may open on this server, signed in as them.
//!
//! - MCP over Streamable HTTP (2025-06-18): `POST <mcp_url>` takes one JSON-RPC message and
//!   answers with JSON (no event streams: `GET` is refused with 405); `initialize` starts a
//!   session, named by the `Mcp-Session-Id` header from then on; `DELETE` ends it.
//! - Authorization (the MCP authorization spec): requests carry `Authorization: Bearer`; without a
//!   valid token the answer is 401 with `WWW-Authenticate` naming the protected resource metadata
//!   (RFC 9728), whose authorization server is this server itself ([`oauth`]): RFC 8414
//!   metadata, dynamic registration, a sign-in page with the person's email address and password
//!   at the sign-in service, PKCE, rotating refresh tokens.
//! - Each session is a design session without a window ([`session`]) that opens files with the
//!   person's personal links, so the hub decides what they may do, as for the app.
//!
//! It listens on `mcp_listen`, behind the reverse proxy that serves `mcp_url` (and
//! `/.well-known/oauth-*` on the same host). Requests are read here rather than with an HTTP
//! library, as the admin dashboard reads its own: each request whole within a few seconds and
//! capped in size, one thread per connection, at most [`MAX_CONNECTIONS`] at once.

mod oauth;
pub mod session;

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use figcraft_collab_net::{ProxyRange, http, password};
use serde_json::{Value, json};

pub use oauth::{ACCESS_LIFETIME, STATE_FILE};
use oauth::{OAuthError, Person};
use session::{Handle, Hub};

/// Most connections handled at once.
pub const MAX_CONNECTIONS: usize = 64;
/// The most a request may take to arrive, and weigh.
const READ_WAIT: Duration = Duration::from_secs(30);
const MAX_REQUEST: usize = 8 << 20;
/// Failed sign-ins from one address, or for one account, within [`FAILURE_WINDOW`] before the page
/// waits.
pub const MAX_FAILURES: usize = 5;
const FAILURE_WINDOW: Duration = Duration::from_secs(15 * 60);
const MAX_FAILURE_KEYS: usize = 4096;
/// Most sessions one person keeps at once (one more ends their oldest).
pub const MAX_SESSIONS_EACH: usize = 4;
/// How long before the sign-in service's token expires it is renewed (seconds).
const RENEW_BEFORE: u64 = 120;

/// What the remote MCP server needs to know.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Its public address, without a trailing slash (`https://kligma.example.com/mcp`).
    pub url: String,
    /// The sign-in service (`accounts_password_base`).
    pub password: String,
    /// This server's own hub, on this machine.
    pub hub: Hub,
    /// The data directory (registered clients and refresh grants are kept there).
    pub data: PathBuf,
    /// Most sessions at once.
    pub max_sessions: usize,
    /// The reverse proxy whose `X-Forwarded-For` is believed.
    pub proxy: Option<ProxyRange>,
}

/// A request as it is read.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    /// The path, without its query.
    pub path: String,
    pub query: Vec<(String, String)>,
    /// Headers, names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Who sent it: the connection's address, or the address the trusted proxy names.
    pub client: Option<IpAddr>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn param(&self, name: &str) -> Option<String> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }

    /// A form body's fields (`application/x-www-form-urlencoded`), or a JSON object's string fields.
    fn form(&self) -> Vec<(String, String)> {
        if self.header("content-type").is_some_and(|c| c.starts_with("application/json")) {
            return serde_json::from_slice::<Value>(&self.body)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .map(|o| o.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string()))).collect())
                .unwrap_or_default();
        }
        crate::dashboard::pairs(&String::from_utf8_lossy(&self.body))
    }
}

/// An answer.
#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    fn json(status: u16, v: &Value) -> Response {
        Response { status, headers: vec![("Content-Type".into(), "application/json".into())], body: v.to_string().into_bytes() }
    }

    fn html(status: u16, body: String) -> Response {
        Response { status, headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into())], body: body.into_bytes() }
    }

    fn empty(status: u16) -> Response {
        Response { status, headers: Vec::new(), body: Vec::new() }
    }

    fn oauth_error(status: u16, e: &OAuthError) -> Response {
        Response::json(status, &json!({"error": e.code, "error_description": e.description}))
    }

    fn with(mut self, k: &str, v: &str) -> Response {
        self.headers.push((k.into(), v.into()));
        self
    }
}

#[derive(Default)]
struct Failures(HashMap<String, VecDeque<Instant>>);

impl Failures {
    fn held_back(&mut self, keys: &[String]) -> bool {
        let now = Instant::now();
        keys.iter().any(|k| {
            self.0.get_mut(k).is_some_and(|q| {
                q.retain(|t| now.duration_since(*t) < FAILURE_WINDOW);
                q.len() >= MAX_FAILURES
            })
        })
    }

    fn failed(&mut self, keys: &[String]) {
        if self.0.len() >= MAX_FAILURE_KEYS {
            let now = Instant::now();
            self.0.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < FAILURE_WINDOW));
            if self.0.len() >= MAX_FAILURE_KEYS {
                self.0.clear();
            }
        }
        for k in keys {
            self.0.entry(k.clone()).or_default().push_back(Instant::now());
        }
    }
}

/// The remote MCP server.
#[derive(Clone)]
pub struct RemoteMcp {
    settings: Arc<Settings>,
    hub: Arc<Hub>,
    oauth: Arc<Mutex<oauth::State>>,
    sessions: Arc<Mutex<HashMap<String, Arc<Mutex<Handle>>>>>,
    failures: Arc<Mutex<Failures>>,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RemoteMcp {
    pub fn new(settings: Settings) -> RemoteMcp {
        let oauth = oauth::State::load(&settings.data);
        let hub = Arc::new(settings.hub.clone());
        RemoteMcp { settings: Arc::new(settings), hub, oauth: Arc::new(Mutex::new(oauth)), sessions: Arc::default(), failures: Arc::default() }
    }

    /// Serve on `listener` until the process ends: its address.
    pub fn serve(self, listener: TcpListener) -> Result<SocketAddr, String> {
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let open = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new()
            .name("remote-mcp".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    let Ok(mut sock) = conn else { continue };
                    if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                        open.fetch_sub(1, Ordering::SeqCst);
                        write_response(&mut sock, &Response::empty(503));
                        continue;
                    }
                    let (me, open) = (self.clone(), open.clone());
                    let spawned = std::thread::Builder::new().name("remote-mcp-request".into()).spawn(move || {
                        if let Some(req) = read_request(&mut sock, me.settings.proxy.as_ref()) {
                            let res = me.handle(&req);
                            write_response(&mut sock, &res);
                        }
                        open.fetch_sub(1, Ordering::SeqCst);
                    });
                    if spawned.is_err() {
                        log::warn!("remote mcp: can't start a thread for a request");
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(addr)
    }

    /// The MCP endpoint's path (`/mcp`).
    fn path(&self) -> String {
        http::Url::parse(&self.settings.url).map(|u| u.path.trim_end_matches('/').to_string()).unwrap_or_default()
    }

    /// The authorization server's issuer: the MCP address's origin.
    fn issuer(&self) -> String {
        http::Url::parse(&self.settings.url).map(|u| u.origin()).unwrap_or_default()
    }

    fn resource_metadata_url(&self) -> String {
        format!("{}/.well-known/oauth-protected-resource{}", self.issuer(), self.path())
    }

    /// Answer `req`.
    pub fn handle(&self, req: &Request) -> Response {
        let path = self.path();
        let p = req.path.as_str();
        let cors = |r: Response| {
            r.with("Access-Control-Allow-Origin", "*")
                .with("Access-Control-Expose-Headers", "Mcp-Session-Id, WWW-Authenticate")
                .with("Access-Control-Allow-Headers", "Authorization, Content-Type, Mcp-Session-Id, Mcp-Protocol-Version, Accept")
                .with("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS")
        };
        if req.method == "OPTIONS" {
            return cors(Response::empty(204));
        }
        let is = |suffix: &str| p == format!("{path}{suffix}");
        let res = match (req.method.as_str(), p) {
            ("GET", _) if p.starts_with("/.well-known/oauth-protected-resource") || is("/.well-known/oauth-protected-resource") => {
                Response::json(200, &self.resource_metadata())
            }
            ("GET", _)
                if p.starts_with("/.well-known/oauth-authorization-server")
                    || p.starts_with("/.well-known/openid-configuration")
                    || is("/.well-known/oauth-authorization-server") =>
            {
                Response::json(200, &self.server_metadata())
            }
            ("POST", _) if is("/oauth/register") => self.register(req),
            ("GET", _) if is("/oauth/authorize") => self.authorize(req),
            ("POST", _) if is("/oauth/authorize") => return self.sign_in(req),
            ("POST", _) if is("/oauth/token") => self.token(req),
            ("POST", _) if is("/oauth/revoke") => {
                if let Some((_, t)) = req.form().into_iter().find(|(k, _)| k == "token") {
                    lock(&self.oauth).revoke(&t);
                }
                Response::empty(200)
            }
            ("POST", _) if p == path => self.mcp(req),
            ("DELETE", _) if p == path => self.end_session(req),
            ("GET", _) if p == path => Response::empty(405).with("Allow", "POST, DELETE"),
            _ => Response::empty(404),
        };
        cors(res)
    }

    fn resource_metadata(&self) -> Value {
        json!({
            "resource": self.settings.url,
            "authorization_servers": [self.issuer()],
            "bearer_methods_supported": ["header"],
            "resource_name": "Kligma",
        })
    }

    fn server_metadata(&self) -> Value {
        let base = &self.settings.url;
        json!({
            "issuer": self.issuer(),
            "authorization_endpoint": format!("{base}/oauth/authorize"),
            "token_endpoint": format!("{base}/oauth/token"),
            "registration_endpoint": format!("{base}/oauth/register"),
            "revocation_endpoint": format!("{base}/oauth/revoke"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
            "scopes_supported": ["kligma"],
        })
    }

    fn register(&self, req: &Request) -> Response {
        let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
            return Response::oauth_error(400, &OAuthError::new("invalid_client_metadata", "the registration must be a JSON object"));
        };
        let uris: Vec<String> =
            body["redirect_uris"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let method = body["token_endpoint_auth_method"].as_str().unwrap_or("none");
        let confidential = match method {
            "none" => false,
            "client_secret_post" | "client_secret_basic" => true,
            _ => {
                return Response::oauth_error(
                    400,
                    &OAuthError::new("invalid_client_metadata", "token_endpoint_auth_method: none, client_secret_post or client_secret_basic"),
                );
            }
        };
        let name = body["client_name"].as_str().unwrap_or_default();
        match lock(&self.oauth).register(name, &uris, confidential, now()) {
            Ok((id, secret)) => {
                let mut out = json!({
                    "client_id": id, "client_id_issued_at": now(), "client_name": name, "redirect_uris": uris,
                    "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
                    "token_endpoint_auth_method": method,
                });
                if let Some(s) = secret {
                    out["client_secret"] = json!(s);
                    out["client_secret_expires_at"] = json!(0);
                }
                Response::json(201, &out)
            }
            Err(e) => Response::oauth_error(400, &e),
        }
    }

    /// The sign-in page for an authorization request.
    fn authorize(&self, req: &Request) -> Response {
        let q = |k: &str| req.param(k);
        let mut st = lock(&self.oauth);
        match st.check_request(&q, &self.settings.url) {
            Ok(r) => {
                let client = st.client(&r.client).map(|c| c.name.clone()).unwrap_or_default();
                match st.page(r, now()) {
                    Ok(nonce) => Response::html(200, self.sign_in_page(&client, &nonce, "", None)),
                    Err(e) => Response::html(503, message_page(&e)),
                }
            }
            Err((true, e)) => {
                let redirect =
                    q("redirect_uri").or_else(|| st.client(&q("client_id").unwrap_or_default()).and_then(|c| c.redirect_uris.first().cloned()));
                match redirect {
                    Some(to) => {
                        redirect_with(&to, &[("error", e.code), ("error_description", &e.description), ("state", &q("state").unwrap_or_default())])
                    }
                    None => Response::html(400, message_page(&e.description)),
                }
            }
            Err((false, e)) => Response::html(400, message_page(&e.description)),
        }
    }

    /// The sign-in page's form: sign in at the sign-in service, then back to the assistant.
    fn sign_in(&self, req: &Request) -> Response {
        let form = req.form();
        let field = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let (nonce, login, pass) = (field("nonce"), field("login").trim().to_string(), field("password"));
        let Some(request) = lock(&self.oauth).page_request(&nonce, now()) else {
            return Response::html(400, message_page("Esta página de inicio de sesión ya venció. Vuelve a conectar Kligma desde tu asistente."));
        };
        let client = lock(&self.oauth).client(&request.client).map(|c| c.name.clone()).unwrap_or_default();
        let page = |status: u16, problem: &str| Response::html(status, self.sign_in_page(&client, &nonce, &login, Some(problem)));
        if login.is_empty() || pass.is_empty() {
            return page(400, "Escribe tu usuario y tu contraseña.");
        }
        let keys: Vec<String> = req.client.map(|ip| format!("ip:{ip}")).into_iter().chain([format!("who:{}", login.to_lowercase())]).collect();
        if lock(&self.failures).held_back(&keys) {
            return page(429, "Demasiados intentos fallidos. Espera unos minutos e inténtalo de nuevo.");
        }
        let tokens = match password::sign_in(&self.settings.password, &login, &pass) {
            Ok(t) => t,
            Err(e) if e.starts_with(password::WRONG) => {
                lock(&self.failures).failed(&keys);
                log::info!("event=mcp_sign_in_failed ip={}", req.client.map_or_else(|| "?".to_string(), |ip| ip.to_string()));
                return page(401, "Usuario o contraseña incorrectos.");
            }
            Err(e) => {
                log::warn!("remote mcp: the sign-in service couldn't be asked: {e}");
                return page(502, "No se puede llegar al servicio de inicio de sesión ahora. Inténtalo en un momento.");
            }
        };
        let me = match self.hub.who(&tokens.access) {
            Ok(me) => me,
            Err(e) => {
                log::warn!("remote mcp: a sign-in wasn't taken: {e}");
                return page(502, "El servidor no aceptó el inicio de sesión. Inténtalo de nuevo.");
            }
        };
        let person =
            Person { id: me.id, email: me.email, name: me.name, access: tokens.access, expires: now() + tokens.expires_in, refresh: tokens.refresh };
        log::info!("event=mcp_signed_in account={}", short(&person.id));
        match lock(&self.oauth).signed_in(&nonce, person, now()) {
            Ok((r, code)) => redirect_with(&r.redirect_uri, &[("code", &code), ("state", &r.state), ("iss", &self.issuer())]),
            Err(e) => Response::html(400, message_page(&e)),
        }
    }

    /// The sign-in page: email address or user name, password, and where to choose a password.
    fn sign_in_page(&self, client: &str, nonce: &str, login: &str, problem: Option<&str>) -> String {
        use crate::dashboard::esc;
        let who = if client.trim().is_empty() { "Tu asistente de IA".to_string() } else { esc(client) };
        let problem = problem.map(|p| format!("<p class=problem role=alert>{}</p>", esc(p))).unwrap_or_default();
        let choose = esc(&password::choose_password_page(&self.settings.password));
        layout(
            "Conectar Kligma",
            &format!(
                "<h1>Conectar Kligma</h1><p><strong>{who}</strong> quiere diseñar en tu nombre en los archivos de Kligma que puedes abrir. \
Inicia sesión con tu cuenta de Kligma (el usuario y la contraseña que usas en la app; si te invitaron por correo, tu usuario es ese correo).</p>{problem}\
<form method=post><input type=hidden name=nonce value=\"{}\">\
<label for=login>Usuario</label><input id=login name=login type=text autocomplete=username autocapitalize=none spellcheck=false required value=\"{}\" autofocus>\
<label for=password>Contraseña</label><input id=password name=password type=password autocomplete=current-password required>\
<button type=submit>Iniciar sesión y permitir</button></form>\
<p class=note>¿Primera vez o la olvidaste? <a href=\"{choose}\" rel=noreferrer>Elige tu contraseña</a>.</p>\
<p class=note>Solo podrá hacer en cada archivo lo que tú puedes hacer. Para quitarle el acceso, elimina el conector en tu asistente.</p>",
                esc(nonce),
                esc(login)
            ),
        )
    }

    fn token(&self, req: &Request) -> Response {
        let form = req.form();
        let field = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        // client_secret_basic: the client's id and secret in the Authorization header.
        let basic = req.header("authorization").and_then(|h| h.strip_prefix("Basic ")).and_then(|b| {
            use base64::Engine as _;
            let text = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b.trim()).ok()?).ok()?;
            let (id, secret) = text.split_once(':')?;
            Some((http::decode(id), http::decode(secret)))
        });
        let client = basic.as_ref().map(|(i, _)| i.clone()).or_else(|| field("client_id")).unwrap_or_default();
        let secret = basic.map(|(_, s)| s).or_else(|| field("client_secret"));
        let mut st = lock(&self.oauth);
        if !st.client_authenticated(&client, secret.as_deref()) {
            return Response::oauth_error(401, &OAuthError::new("invalid_client", "unknown app, or wrong secret"));
        }
        if let Some(r) = field("resource").filter(|r| !r.is_empty())
            && r.trim_end_matches('/') != self.settings.url
        {
            return Response::oauth_error(400, &OAuthError::new("invalid_target", "this server only gives tokens for itself"));
        }
        let issued = match field("grant_type").as_deref() {
            Some("authorization_code") => st.exchange(
                &field("code").unwrap_or_default(),
                &client,
                field("redirect_uri").as_deref(),
                &field("code_verifier").unwrap_or_default(),
                now(),
            ),
            Some("refresh_token") => st.refresh(&field("refresh_token").unwrap_or_default(), &client, now()),
            _ => Err(OAuthError::new("unsupported_grant_type", "authorization_code or refresh_token")),
        };
        match issued {
            Ok(t) => Response::json(
                200,
                &json!({"access_token": t.access, "token_type": "Bearer", "expires_in": t.expires_in, "refresh_token": t.refresh, "scope": "kligma"}),
            ),
            Err(e) => Response::oauth_error(400, &e),
        }
    }

    /// The person a bearer token stands for, with a sign-in service token good for a while: the
    /// grant's key and the person, or the 401 to answer.
    fn bearer(&self, req: &Request) -> Result<(String, Person), Response> {
        let unauthorized = |why: Option<&str>| {
            let mut v = format!("Bearer resource_metadata=\"{}\"", self.resource_metadata_url());
            if let Some(w) = why {
                v.push_str(&format!(", error=\"invalid_token\", error_description=\"{w}\""));
            }
            Response::json(401, &json!({"error": "unauthorized"})).with("WWW-Authenticate", &v)
        };
        let Some(token) = req.header("authorization").and_then(|h| h.strip_prefix("Bearer ")).map(str::trim) else {
            return Err(unauthorized(None));
        };
        let Some((key, grant)) = lock(&self.oauth).bearer(token, now()) else { return Err(unauthorized(Some("the token is unknown or expired"))) };
        let mut person = grant.person;
        if person.expires <= now() + RENEW_BEFORE {
            match password::refresh(&self.settings.password, &person.refresh) {
                Ok(t) => {
                    person.access = t.access;
                    person.refresh = t.refresh;
                    person.expires = now() + t.expires_in;
                    lock(&self.oauth).renewed(&key, person.clone());
                }
                Err(e) => {
                    log::info!("event=mcp_sign_in_ended account={} reason={e}", short(&person.id));
                    lock(&self.oauth).end(&key);
                    return Err(unauthorized(Some("your sign-in has expired: sign in again")));
                }
            }
        }
        Ok((key, person))
    }

    fn mcp(&self, req: &Request) -> Response {
        let (_, person) = match self.bearer(req) {
            Ok(p) => p,
            Err(r) => return r,
        };
        let msg = match serde_json::from_slice::<Value>(&req.body) {
            Ok(m @ Value::Object(_)) => m,
            Ok(_) => return Response::json(400, &rpc_error(Value::Null, -32600, "send one JSON-RPC message (batches aren't taken)")),
            Err(e) => return Response::json(400, &rpc_error(Value::Null, -32700, &format!("parse error: {e}"))),
        };
        let initialize = msg["method"] == "initialize";
        let (sid, handle) = match req.header("mcp-session-id") {
            _ if initialize => match self.new_session(&person) {
                Ok(s) => s,
                Err(e) => return Response::json(503, &rpc_error(msg["id"].clone(), -32000, &e)),
            },
            Some(sid) => match lock(&self.sessions).get(sid).cloned() {
                Some(h) if lock(&h).account == person.id => (sid.to_string(), h),
                _ => return Response::json(404, &rpc_error(msg["id"].clone(), -32001, "no such session: initialize again")),
            },
            None => return Response::json(400, &rpc_error(msg["id"].clone(), -32600, "no Mcp-Session-Id: initialize first")),
        };
        let out = lock(&handle).send(msg, &person.access);
        match out {
            Some(Some(reply)) => Response::json(200, &reply).with("Mcp-Session-Id", &sid),
            Some(None) => Response::empty(202).with("Mcp-Session-Id", &sid),
            None => {
                lock(&self.sessions).remove(&sid);
                Response::json(404, &rpc_error(Value::Null, -32001, "the session ended: initialize again"))
            }
        }
    }

    /// A new session for `person`: its id and handle. The oldest idle sessions go when there are
    /// too many (theirs first).
    fn new_session(&self, person: &Person) -> Result<(String, Arc<Mutex<Handle>>), String> {
        let mut all = lock(&self.sessions);
        // Sessions whose thread ended on its own are gone.
        all.retain(|_, h| h.try_lock().map_or(true, |h| h.last.elapsed() < session::IDLE));
        let oldest = |all: &HashMap<String, Arc<Mutex<Handle>>>, mine: bool| {
            all.iter()
                .filter_map(|(k, h)| h.try_lock().ok().map(|h| (k.clone(), h.last, h.account.clone())))
                .filter(|(_, _, a)| !mine || *a == person.id)
                .min_by_key(|(_, t, _)| *t)
                .map(|(k, _, _)| k)
        };
        let mine = all.values().filter(|h| h.try_lock().is_ok_and(|h| h.account == person.id)).count();
        if mine >= MAX_SESSIONS_EACH
            && let Some(k) = oldest(&all, true)
        {
            all.remove(&k);
        }
        if all.len() >= self.settings.max_sessions {
            match oldest(&all, false) {
                Some(k) => {
                    all.remove(&k);
                }
                None => return Err("the server is busy: try again in a moment".into()),
            }
        }
        let sid = oauth::random(24)?;
        let handle = Arc::new(Mutex::new(Handle::start(self.hub.clone(), &person.id, &person.name)?));
        all.insert(sid.clone(), handle.clone());
        log::info!("event=mcp_session account={} sessions={}", short(&person.id), all.len());
        Ok((sid, handle))
    }

    fn end_session(&self, req: &Request) -> Response {
        let (_, person) = match self.bearer(req) {
            Ok(p) => p,
            Err(r) => return r,
        };
        let Some(sid) = req.header("mcp-session-id") else { return Response::empty(400) };
        let mut all = lock(&self.sessions);
        match all.get(sid) {
            Some(h) if lock(h).account == person.id => {
                all.remove(sid);
                Response::empty(200)
            }
            _ => Response::empty(404),
        }
    }
}

/// The first characters of an id, for logs.
fn short(id: &str) -> String {
    id.chars().take(16).collect()
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// A 302 to `to` with `params` added to its query.
fn redirect_with(to: &str, params: &[(&str, &str)]) -> Response {
    let mut url = to.to_string();
    let mut sep = if url.contains('?') { '&' } else { '?' };
    for (k, v) in params {
        if v.is_empty() {
            continue;
        }
        url.push(sep);
        url.push_str(&format!("{k}={}", http::encode(v)));
        sep = '&';
    }
    Response::empty(302).with("Location", &url)
}

fn message_page(text: &str) -> String {
    layout("Kligma", &format!("<h1>Kligma</h1><p>{}</p>", crate::dashboard::esc(text)))
}

fn layout(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=es><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>{}</title>\
<style>:root{{color-scheme:light dark;--bg:#f6f6f7;--card:#fff;--text:#1d1d1f;--muted:#555;--line:#c8c8cc;--accent:#2457d6;--bad:#b3261e}}\
@media (prefers-color-scheme:dark){{:root{{--bg:#151516;--card:#1f1f21;--text:#f2f2f3;--muted:#b4b4b8;--line:#4a4a4f;--accent:#8fb0ff;--bad:#ffb4ab}}}}\
body{{margin:0;background:var(--bg);color:var(--text);font:16px/1.5 system-ui,sans-serif}}main{{max-width:26rem;margin:8vh auto;padding:2rem;background:var(--card);border-radius:12px}}\
h1{{font-size:1.4rem;margin:0 0 .5rem}}label{{display:block;margin-top:1rem;font-weight:600}}input{{box-sizing:border-box;width:100%;padding:.6rem;margin-top:.25rem;font:inherit;color:inherit;background:transparent;border:1px solid var(--line);border-radius:8px}}\
button{{margin-top:1.5rem;width:100%;padding:.7rem;font:inherit;font-weight:600;color:#fff;background:#2457d6;border:0;border-radius:8px;cursor:pointer}}\
:focus-visible{{outline:3px solid var(--accent);outline-offset:2px}}.problem{{color:var(--bad);font-weight:600}}.note{{color:var(--muted);font-size:.9rem;margin-top:1.5rem}}</style>\
<main>{body}</main></html>",
        crate::dashboard::esc(title)
    )
}

fn write_response(sock: &mut TcpStream, res: &Response) {
    let reason = match res.status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self' https: http://127.0.0.1:* http://localhost:*; frame-ancestors 'none'; base-uri 'none'\r\n",
        res.status
    );
    for (k, v) in &res.headers {
        let v: String = v.chars().filter(|c| !c.is_control()).collect();
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", res.body.len()));
    let _ = sock.write_all(head.as_bytes()).and_then(|()| sock.write_all(&res.body));
}

/// Read one request whole, within [`READ_WAIT`] and [`MAX_REQUEST`] bytes.
fn read_request(sock: &mut TcpStream, proxy: Option<&ProxyRange>) -> Option<Request> {
    sock.set_read_timeout(Some(READ_WAIT)).ok()?;
    let until = Instant::now() + READ_WAIT;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 64 << 10 || Instant::now() > until {
            return None;
        }
        match sock.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_string(), first.next()?.to_string());
    let mut headers = Vec::new();
    for line in lines {
        let Some((k, v)) = line.split_once(':') else { continue };
        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let length: usize = match headers.iter().find(|(k, _)| k == "content-length") {
        Some((_, v)) => v.parse().ok()?,
        None => 0,
    };
    if length > MAX_REQUEST || headers.iter().any(|(k, _)| k == "transfer-encoding") {
        return None;
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < length {
        if Instant::now() > until {
            return None;
        }
        match sock.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(length);
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    // Behind the trusted proxy (or one on this machine) the connection is the proxy's: the address
    // it adds last is the client's. From anywhere else the header is the client's own word.
    let peer = sock.peer_addr().ok().map(|a| a.ip());
    let forwarded = headers.iter().find(|(k, _)| k == "x-forwarded-for").map(|(_, v)| v.clone());
    let client = match (peer, forwarded) {
        (Some(p), Some(f)) if p.is_loopback() || proxy.is_some_and(|r| r.contains(p)) => {
            f.rsplit(',').next().and_then(|a| a.trim().parse().ok()).or(Some(p))
        }
        (p, _) => p,
    };
    Some(Request { method, path: http::decode(path), query: crate::dashboard::pairs(query), headers, body, client })
}
