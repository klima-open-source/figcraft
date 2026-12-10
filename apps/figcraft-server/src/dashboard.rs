//! The admin dashboard: web pages where the server's administrators (`superadmins`) see the whole
//! server (totals, every organization with its people, projects, files, design system, skills and
//! activity, and everyone in any organization), make an organization for its owner, give one
//! another owner and delete one. Its text is Spanish, for Unergy's administrators. It listens on
//! `admin_listen`, behind the reverse proxy that serves `admin_url`. People sign in on its own form
//! with their email address (or user name) and password at the sign-in service
//! (`accounts_password_base`): the dashboard asks the service for a token and never keeps the
//! password. Without a sign-in service it signs people in with the server's identity provider
//! instead (OAuth with PKCE, as a public client registered once).
//!
//! The page is server-rendered HTML with no script. It holds no power of its own: every change is
//! asked of the server's own hub on an account connection with the person's access token, so the
//! server checks the token, refuses whoever isn't an administrator and records what was done, as
//! for the app. Sessions live in memory (a restart signs everyone out) and end with the token.
//!
//! Requests are read here rather than with an HTTP library: a few small forms, each request read
//! whole within a few seconds and capped in size, one connection at a time per thread, at most
//! [`MAX_CONNECTIONS`] at once.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use figcraft_collab::message::{Access, Admin, AdminAccount, AdminOrgDetail, AdminOrgRow, AdminOverview, AdminReply, AuditEntry, Role, SkillInfo};
use figcraft_collab_net::invite::Endpoint;
use figcraft_collab_net::{NetLimits, http, manage, oauth, password};
use serde::{Deserialize, Serialize};

/// The session cookie: only over https, never read by a page, never sent from another site.
pub const COOKIE: &str = "__Host-kligma_admin";
/// The sign-in form's cookie: the same one-use token as the form's hidden field.
pub const LOGIN_COOKIE: &str = "__Host-kligma_login";
/// Failed sign-ins from one address, or for one account, within [`FAILURE_WINDOW`] before the form
/// waits.
pub const MAX_FAILURES: usize = 5;
const FAILURE_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Addresses and accounts with recent failures kept at most.
const MAX_FAILURE_KEYS: usize = 4096;
/// The longest a session lasts, whatever the token says.
const MAX_SESSION: Duration = Duration::from_secs(8 * 3600);
/// How long a sign-in may take at the provider, and how many may be under way at once.
const PENDING_WAIT: Duration = Duration::from_secs(600);
const MAX_PENDING: usize = 256;
/// Most sessions kept at once (the oldest goes).
const MAX_SESSIONS: usize = 256;
/// Most connections handled at once, and the most a request may take to arrive and weigh.
pub const MAX_CONNECTIONS: usize = 32;
const READ_WAIT: Duration = Duration::from_secs(10);
const MAX_REQUEST: usize = 32 << 10;
/// How long a request to the hub may take.
const HUB_WAIT: Duration = Duration::from_secs(20);
/// Where the client id the provider gave the dashboard is kept, in the data directory.
const CLIENT_FILE: &str = "dashboard-client.json";

/// What the dashboard needs to know.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Its public address, ending in `/` (`admin_url`).
    pub url: String,
    /// The identity provider and resource (empty when people sign in with a password).
    pub issuer: String,
    pub resource: String,
    /// The sign-in service for email addresses and passwords (`accounts_password_base`): when
    /// set, the dashboard's own form signs people in there.
    pub password: Option<String>,
    /// The server's own hub, on this machine.
    pub hub: Endpoint,
    pub limits: NetLimits,
    /// The data directory (the registered client id is kept there).
    pub data: PathBuf,
}

/// A request as the dashboard reads it.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    /// The path, without its query.
    pub path: String,
    pub query: Vec<(String, String)>,
    /// The form's fields (a POST's `application/x-www-form-urlencoded` body).
    pub form: Vec<(String, String)>,
    pub cookies: Vec<(String, String)>,
    /// The `Origin` header, when sent.
    pub origin: Option<String>,
    /// Who sent it: the connection's address, or the address the proxy on this machine names.
    pub client: Option<IpAddr>,
}

impl Request {
    fn field(&self, name: &str) -> &str {
        self.form.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v.as_str())
    }

    fn param(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Every value sent for cookie `name`: a browser can hold two of one name (one set over
    /// https with `__Host-`, one over plain http without it) and send both.
    fn cookies_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.cookies.iter().filter(move |(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// An answer.
#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Response {
    fn page(status: u16, body: String) -> Response {
        Response { status, headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into())], body }
    }

    fn redirect(to: &str) -> Response {
        Response { status: 303, headers: vec![("Location".into(), to.to_string())], body: String::new() }
    }

    fn with_cookie(self, value: &str, max_age: u64) -> Response {
        self.with_named_cookie(COOKIE, value, max_age)
    }

    fn with_named_cookie(mut self, name: &str, value: &str, max_age: u64) -> Response {
        self.headers.push(("Set-Cookie".into(), format!("{name}={value}; Path=/; Max-Age={max_age}; Secure; HttpOnly; SameSite=Strict")));
        self
    }
}

/// What a page shows once after a change: its text, and whether the change failed.
type Notice = Option<(String, bool)>;

/// Someone signed in.
struct Session {
    email: String,
    token: String,
    csrf: String,
    until: Instant,
    /// What the last change did (shown once), and whether it failed.
    notice: Notice,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Session>,
    /// Sign-ins under way at the provider: their state, and the verifier and start. With a
    /// password, the sign-in forms shown: their one-use token, and when.
    pending: HashMap<String, (String, Instant)>,
    /// When sign-ins failed lately, per address (`ip:…`) and per account (`who:…`).
    failures: HashMap<String, VecDeque<Instant>>,
}

/// The client id kept for a provider and a redirect.
#[derive(Serialize, Deserialize)]
struct Client {
    issuer: String,
    redirect: String,
    client_id: String,
}

/// The dashboard.
#[derive(Clone)]
pub struct Dashboard {
    settings: Arc<Settings>,
    state: Arc<Mutex<State>>,
}

impl Dashboard {
    pub fn new(settings: Settings) -> Dashboard {
        Dashboard { settings: Arc::new(settings), state: Arc::new(Mutex::new(State::default())) }
    }

    /// Serve on `listener` until the process ends: its address.
    pub fn serve(self, listener: TcpListener) -> Result<SocketAddr, String> {
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let open = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new()
            .name("dashboard".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    let Ok(mut sock) = conn else { continue };
                    if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                        open.fetch_sub(1, Ordering::SeqCst);
                        write_response(&mut sock, &Response::page(503, String::new()), &self.settings);
                        continue;
                    }
                    let (me, open) = (self.clone(), open.clone());
                    let spawned = std::thread::Builder::new().name("dashboard-request".into()).spawn(move || {
                        if let Some(mut req) = read_request(&mut sock) {
                            if !secure(&me.settings) {
                                // Over plain http (a loopback admin_url) the cookies were set without
                                // the `__Host-` prefix: read them under the names the dashboard uses.
                                for (name, _) in &mut req.cookies {
                                    if [COOKIE, LOGIN_COOKIE].iter().any(|c| c.strip_prefix("__Host-") == Some(name.as_str())) {
                                        *name = format!("__Host-{name}");
                                    }
                                }
                            }
                            let res = me.handle(&req);
                            write_response(&mut sock, &res, &me.settings);
                        }
                        open.fetch_sub(1, Ordering::SeqCst);
                    });
                    if spawned.is_err() {
                        log::warn!("dashboard: can't start a thread for a request");
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(addr)
    }

    /// The path the dashboard is served under (`/admin/`).
    fn base(&self) -> String {
        http::Url::parse(&self.settings.url).map(|u| u.path).unwrap_or_else(|_| "/".into())
    }

    fn redirect_uri(&self) -> String {
        format!("{}callback", self.settings.url)
    }

    /// Answer `req`.
    pub fn handle(&self, req: &Request) -> Response {
        let base = self.base();
        if req.path == base.trim_end_matches('/') && base != "/" {
            return Response::redirect(&base);
        }
        let Some(route) = req.path.strip_prefix(&base) else { return Response::page(404, self.message("No encontrado", "Aquí no hay nada.")) };
        // The session of the first sid this dashboard knows, of those the browser sent.
        let sid = {
            let st = self.lock();
            req.cookies_named(COOKIE).find(|s| st.sessions.contains_key(*s)).or_else(|| req.cookie(COOKIE)).map(str::to_string)
        };
        let parts: Vec<&str> = route.split('/').collect();
        match (req.method.as_str(), parts.as_slice()) {
            ("GET", ["login"]) if self.settings.password.is_some() => self.sign_in(200, None),
            ("GET", ["login"]) => self.login(),
            ("GET", ["callback"]) if self.settings.password.is_none() => self.callback(req),
            ("POST", ["login"]) if self.settings.password.is_some() => self.password_sign_in(req),
            ("GET", page) => {
                let Some(sid) = sid.as_deref() else { return self.sign_in(200, None) };
                let Some((email, csrf, notice)) = self.session(sid) else { return self.sign_in(200, None) };
                let Some(token) = self.token(sid) else { return self.sign_in(200, None) };
                let me = Me { email: &email, csrf: &csrf, notice };
                match page {
                    [""] => self.overview(&token, me),
                    ["accounts"] => self.accounts(&token, me),
                    ["orgs", org] if valid_id(org) => self.org(&token, org, me),
                    ["orgs", org, "skills", skill] if valid_id(org) && valid_id(skill) => self.skill(&token, org, skill, me),
                    _ => Response::page(404, self.message("No encontrado", "Aquí no hay nada.")),
                }
            }
            ("POST", action) => {
                let Some(sid) = sid else { return Response::redirect(&base) };
                if !self.same_origin(req) || !self.csrf_ok(&sid, req.field("csrf")) {
                    return Response::page(403, self.message("Este formulario venció", "Vuelve al panel e inténtalo de nuevo."));
                }
                if action == ["logout"] {
                    self.lock().sessions.remove(&sid);
                    return Response::redirect(&base).with_cookie("", 0);
                }
                let back = self.act(&sid, action, req);
                Response::redirect(&back)
            }
            _ => Response::page(404, self.message("No encontrado", "Aquí no hay nada.")),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Session `sid`'s email address and form token, and its notice (taken), while it lasts.
    fn session(&self, sid: &str) -> Option<(String, String, Notice)> {
        let mut st = self.lock();
        let now = Instant::now();
        st.sessions.retain(|_, s| s.until > now);
        let s = st.sessions.get_mut(sid)?;
        Some((s.email.clone(), s.csrf.clone(), s.notice.take()))
    }

    fn token(&self, sid: &str) -> Option<String> {
        let st = self.lock();
        st.sessions.get(sid).filter(|s| s.until > Instant::now()).map(|s| s.token.clone())
    }

    fn csrf_ok(&self, sid: &str, sent: &str) -> bool {
        let st = self.lock();
        st.sessions.get(sid).is_some_and(|s| s.until > Instant::now() && same(s.csrf.as_bytes(), sent.as_bytes()))
    }

    /// A form posted from another site is refused even before its token is checked.
    fn same_origin(&self, req: &Request) -> bool {
        let Some(origin) = req.origin.as_deref() else { return true };
        origin_of(&self.settings.url).is_some_and(|o| o.eq_ignore_ascii_case(origin.trim_end_matches('/')))
    }

    fn notice(&self, sid: &str, text: String, failed: bool) {
        if let Some(s) = self.lock().sessions.get_mut(sid) {
            s.notice = Some((text, failed));
        }
    }

    /// Ask the server's hub `req` as the person with `token`.
    fn ask(&self, token: &str, req: Admin) -> Result<AdminReply, String> {
        let (accounts, replies) = manage::account(&self.settings.hub, token, vec![req], &self.settings.limits, HUB_WAIT)?;
        if accounts.me.is_none() {
            return Err("tu sesión terminó: vuelve a iniciar sesión".into());
        }
        replies.into_iter().next().ok_or_else(|| "el servidor no respondió".into())
    }

    /// Sign in the person whose access token this is, if they are one of the server's
    /// administrators: their session id. `expires_in`: the token's life in seconds (0: unknown).
    pub fn sign_in_with_token(&self, token: &str, expires_in: u64) -> Result<String, String> {
        let (accounts, replies) = manage::account(&self.settings.hub, token, vec![Admin::AllOrgs], &self.settings.limits, HUB_WAIT)?;
        let me = accounts.me.ok_or("the server didn't take the sign-in")?;
        match replies.into_iter().next() {
            Some(AdminReply::AllOrgs(_)) => {}
            Some(AdminReply::Failed { .. }) => return Err(NOT_ADMIN.into()),
            _ => return Err("the server doesn't know the administrators' requests (update it)".into()),
        }
        let life = if expires_in == 0 { Duration::from_secs(3600) } else { Duration::from_secs(expires_in) };
        let sid = random(24)?;
        let session = Session {
            email: me.email.clone(),
            token: token.to_string(),
            csrf: random(24)?,
            until: Instant::now() + life.min(MAX_SESSION),
            notice: None,
        };
        let mut st = self.lock();
        let now = Instant::now();
        st.sessions.retain(|_, s| s.until > now);
        if st.sessions.len() >= MAX_SESSIONS {
            let oldest = st.sessions.iter().min_by_key(|(_, s)| s.until).map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                st.sessions.remove(&k);
            }
        }
        st.sessions.insert(sid.clone(), session);
        log::info!("event=dashboard_signed_in account={}", me.id);
        Ok(sid)
    }

    /// The client id the provider knows the dashboard by, registering it the first time.
    fn client_id(&self, p: &oauth::Provider) -> Result<String, String> {
        let path = self.settings.data.join(CLIENT_FILE);
        let redirect = self.redirect_uri();
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(c) = serde_json::from_str::<Client>(&text)
            && c.issuer == self.settings.issuer
            && c.redirect == redirect
            && !c.client_id.is_empty()
        {
            return Ok(c.client_id);
        }
        let client_id = oauth::register_web(p, "Kligma admin dashboard", &redirect)?;
        let kept = Client { issuer: self.settings.issuer.clone(), redirect, client_id: client_id.clone() };
        if let Err(e) = serde_json::to_string(&kept).map_err(|e| e.to_string()).and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
            log::warn!("dashboard: couldn't keep its client id in {} ({e}); it registers again next time", path.display());
        }
        Ok(client_id)
    }

    /// The sign-in page, as a response (`problem`: why the last try didn't work). With a password
    /// it holds the form, with a one-use token in a field and in a cookie.
    fn sign_in(&self, status: u16, problem: Option<&str>) -> Response {
        if self.settings.password.is_none() {
            return Response::page(status, self.sign_in_page(problem));
        }
        let Ok(nonce) = random(24) else { return Response::page(500, self.message("Algo falló", "Inténtalo de nuevo.")) };
        {
            let mut st = self.lock();
            let now = Instant::now();
            st.pending.retain(|_, (_, at)| now.duration_since(*at) < PENDING_WAIT);
            if st.pending.len() >= MAX_PENDING {
                let oldest = st.pending.iter().min_by_key(|(_, (_, at))| *at).map(|(k, _)| k.clone());
                if let Some(k) = oldest {
                    st.pending.remove(&k);
                }
            }
            st.pending.insert(nonce.clone(), (String::new(), now));
        }
        Response::page(status, self.password_page(problem, &nonce)).with_named_cookie(LOGIN_COOKIE, &nonce, PENDING_WAIT.as_secs())
    }

    /// Whether any of `keys` failed too often lately (and forget failures out of the window).
    fn held_back(&self, keys: &[String]) -> bool {
        let mut st = self.lock();
        let now = Instant::now();
        st.failures.retain(|_, times| {
            while times.front().is_some_and(|t| now.duration_since(*t) >= FAILURE_WINDOW) {
                times.pop_front();
            }
            !times.is_empty()
        });
        keys.iter().any(|k| st.failures.get(k).is_some_and(|t| t.len() >= MAX_FAILURES))
    }

    fn failed_sign_in(&self, keys: &[String]) {
        let mut st = self.lock();
        let now = Instant::now();
        for k in keys {
            if !st.failures.contains_key(k) && st.failures.len() >= MAX_FAILURE_KEYS {
                continue;
            }
            st.failures.entry(k.clone()).or_default().push_back(now);
        }
    }

    /// The sign-in form sent: ask the sign-in service for a token with the email address (or user
    /// name) and password, and sign in an administrator with it. The password is used for that
    /// one request and kept nowhere.
    fn password_sign_in(&self, req: &Request) -> Response {
        let Some(service) = self.settings.password.clone() else { return Response::page(404, self.message("No encontrado", "Aquí no hay nada.")) };
        let sent = req.field("csrf");
        let one_use = self.lock().pending.remove(sent).filter(|(_, at)| at.elapsed() < PENDING_WAIT).is_some();
        let (origin_ok, cookie_ok) = (self.same_origin(req), req.cookies_named(LOGIN_COOKIE).any(|c| same(c.as_bytes(), sent.as_bytes())));
        if !origin_ok || !one_use || !cookie_ok {
            log::info!(
                "event=dashboard_form_refused origin_ok={origin_ok} one_use={one_use} cookie_ok={cookie_ok} cookie_sent={} origin={:?}",
                req.cookie(LOGIN_COOKIE).is_some(),
                req.origin.as_deref().unwrap_or("-")
            );
            return self.sign_in(403, Some("Este formulario venció. Inténtalo de nuevo."));
        }
        let login = req.field("login").trim().to_lowercase();
        let secret = req.field("password");
        if login.is_empty() || secret.is_empty() {
            return self.sign_in(400, Some("Escribe tu correo (o usuario) y tu contraseña."));
        }
        let mut keys = vec![format!("who:{login}")];
        if let Some(ip) = req.client {
            keys.push(format!("ip:{ip}"));
        }
        if self.held_back(&keys) {
            return self.sign_in(429, Some("Demasiados intentos fallidos. Espera unos minutos e inténtalo de nuevo."));
        }
        let tokens = match password::sign_in(&service, &login, secret) {
            Ok(t) => t,
            Err(e) if e.starts_with(password::WRONG) => {
                self.failed_sign_in(&keys);
                log::info!("event=dashboard_sign_in_failed ip={}", req.client.map_or_else(|| "?".to_string(), |ip| ip.to_string()));
                return self.sign_in(401, Some("Correo o contraseña incorrectos."));
            }
            Err(e) => {
                log::warn!("dashboard: the sign-in service couldn't be asked: {e}");
                return self.sign_in(502, Some("No se puede llegar al servicio de inicio de sesión ahora. Inténtalo en un momento."));
            }
        };
        match self.sign_in_with_token(&tokens.access, tokens.expires_in) {
            Ok(sid) => {
                let life = if tokens.expires_in == 0 { 3600 } else { tokens.expires_in };
                Response::redirect(&self.base()).with_cookie(&sid, life.clamp(60, MAX_SESSION.as_secs())).with_named_cookie(LOGIN_COOKIE, "", 0)
            }
            Err(e) if e == NOT_ADMIN => {
                Response::page(403, self.message("No eres administrador", NOT_ADMIN_TEXT)).with_named_cookie(LOGIN_COOKIE, "", 0)
            }
            Err(e) => {
                log::warn!("dashboard: a sign-in wasn't taken: {e}");
                self.sign_in(502, Some("El servidor no aceptó el inicio de sesión. Inténtalo de nuevo."))
            }
        }
    }

    /// The sign-in form (password sign-ins): email address or user name, password, the one-use
    /// token, and where to choose a password.
    fn password_page(&self, problem: Option<&str>, nonce: &str) -> String {
        let problem = problem.map_or(String::new(), |p| format!("<p class=\"notice failed\" role=alert>{}</p>", esc(p)));
        let base = esc(&self.base());
        let choose = self.settings.password.as_deref().map_or(String::new(), |s| {
            format!(
                "<p class=muted>¿Primera vez o la olvidaste? <a href=\"{}\" rel=noreferrer>Elige tu contraseña</a>.</p>",
                esc(&format!("{}/accounts/password/reset/", s.trim_end_matches('/')))
            )
        });
        layout(
            "Iniciar sesión",
            &format!(
                "<main class=narrow>{LOGO_BLOCK}<section class=card><h1>Administración de Kligma</h1><p class=muted>Inicia sesión con tu cuenta de Unergy para ver todo el servidor, crear organizaciones y elegir sus dueños. Solo entran los administradores de este servidor.</p>{problem}<form method=post action=\"{base}login\" class=signin><input type=hidden name=csrf value=\"{nonce}\"><label for=login>Correo o usuario</label><input id=login name=login type=text autocomplete=username autocapitalize=none spellcheck=false required autofocus><label for=password>Contraseña</label><input id=password name=password type=password autocomplete=current-password required><button class=\"button primary\" type=submit>Iniciar sesión</button></form>{choose}</section></main>",
                nonce = esc(nonce)
            ),
        )
        .replace("{logo}", oauth::LOGO)
    }

    fn login(&self) -> Response {
        let started = oauth::provider(&self.settings.issuer).and_then(|p| {
            let client = self.client_id(&p)?;
            oauth::start_web(&p, &client, &self.redirect_uri(), &self.settings.resource)
        });
        let start = match started {
            Ok(s) => s,
            Err(e) => {
                log::warn!("dashboard: can't start a sign-in: {e}");
                return Response::page(
                    502,
                    self.sign_in_page(Some("No se puede llegar al proveedor de inicio de sesión ahora. Inténtalo en un momento.")),
                );
            }
        };
        let mut st = self.lock();
        let now = Instant::now();
        st.pending.retain(|_, (_, at)| now.duration_since(*at) < PENDING_WAIT);
        if st.pending.len() >= MAX_PENDING {
            return Response::page(503, self.sign_in_page(Some("Hay demasiados inicios de sesión en curso. Inténtalo en unos minutos.")));
        }
        st.pending.insert(start.state.clone(), (start.verifier, now));
        Response::redirect(&start.url)
    }

    fn callback(&self, req: &Request) -> Response {
        let failed = |text: &str| Response::page(400, self.sign_in_page(Some(text)));
        let unfinished = "El inicio de sesión no terminó. Inténtalo de nuevo.";
        let expired = "Este inicio de sesión venció. Inténtalo de nuevo.";
        let Some(state) = req.param("state") else { return failed(unfinished) };
        let Some((verifier, at)) = self.lock().pending.remove(state) else { return failed(expired) };
        if at.elapsed() >= PENDING_WAIT {
            return failed(expired);
        }
        if req.param("error").is_some() {
            return failed("El inicio de sesión fue rechazado.");
        }
        let Some(code) = req.param("code").filter(|c| !c.is_empty()) else { return failed(unfinished) };
        let tokens = oauth::provider(&self.settings.issuer).and_then(|p| {
            let client = self.client_id(&p)?;
            oauth::finish_web(&p, &client, &self.redirect_uri(), code, &verifier, &self.settings.resource)
        });
        let tokens = match tokens {
            Ok(t) => t,
            Err(e) => {
                log::warn!("dashboard: a sign-in couldn't be finished: {e}");
                return failed("No se pudo terminar el inicio de sesión. Inténtalo de nuevo.");
            }
        };
        match self.sign_in_with_token(&tokens.access, tokens.expires_in) {
            Ok(sid) => {
                let age = tokens.expires_in.clamp(60, MAX_SESSION.as_secs());
                Response::redirect(&self.base()).with_cookie(&sid, age)
            }
            Err(e) if e == NOT_ADMIN => Response::page(403, self.message("No eres administrador", NOT_ADMIN_TEXT)),
            Err(e) => {
                log::warn!("dashboard: a sign-in wasn't taken: {e}");
                failed("El servidor no aceptó el inicio de sesión. Inténtalo de nuevo.")
            }
        }
    }

    /// Do a form's change, and note what came of it for the next page: the page to go back to.
    fn act(&self, sid: &str, action: &[&str], req: &Request) -> String {
        let base = self.base();
        let Some(token) = self.token(sid) else { return base };
        let (request, done, back) = match action {
            ["orgs"] => {
                let (name, owner) = (req.field("name").trim(), req.field("owner").trim());
                (Admin::CreateOrgFor { name: name.into(), owner: owner.into() }, format!("Se creó {name}; {owner} es su dueño."), base.clone())
            }
            ["orgs", org, "owner"] if valid_id(org) => {
                let email = req.field("email").trim();
                (Admin::SetOrgOwner { org: (*org).into(), email: email.into() }, format!("{email} ahora es dueño."), format!("{base}orgs/{org}"))
            }
            ["orgs", org, "delete"] if valid_id(org) => {
                if req.field("confirm") != "yes" {
                    self.notice(sid, "Marca la casilla para confirmar que quieres eliminarla.".into(), true);
                    return format!("{base}orgs/{org}");
                }
                (Admin::DeleteOrg { org: (*org).into() }, "La organización fue eliminada.".into(), base.clone())
            }
            _ => {
                self.notice(sid, "El panel no hace eso.".into(), true);
                return base;
            }
        };
        match self.ask(&token, request) {
            Ok(AdminReply::Failed { reason }) => self.notice(sid, capitalized(&reason), true),
            Ok(_) => self.notice(sid, done, false),
            Err(e) => self.notice(sid, capitalized(&e), true),
        }
        back
    }

    fn overview(&self, token: &str, me: Me) -> Response {
        match self.ask(token, Admin::AdminOverview) {
            Ok(AdminReply::AdminOverview(o)) => Response::page(200, self.overview_page(&me, &o)),
            other => self.problem(&me, "Resumen", other),
        }
    }

    fn org(&self, token: &str, org: &str, me: Me) -> Response {
        match self.ask(token, Admin::AdminOrg { org: org.into() }) {
            Ok(AdminReply::AdminOrg(d)) => Response::page(200, self.org_page(&me, &d)),
            other => self.problem(&me, "Organización", other),
        }
    }

    fn skill(&self, token: &str, org: &str, skill: &str, me: Me) -> Response {
        match self.ask(token, Admin::AdminOrg { org: org.into() }) {
            Ok(AdminReply::AdminOrg(d)) => match d.skills.iter().find(|s| s.id == skill) {
                Some(s) => Response::page(200, self.skill_page(&me, &d, s)),
                None => Response::page(404, self.message("No encontrada", "Esa habilidad ya no está en la organización.")),
            },
            other => self.problem(&me, "Habilidad", other),
        }
    }

    fn accounts(&self, token: &str, me: Me) -> Response {
        match self.ask(token, Admin::AdminAccounts) {
            Ok(AdminReply::AdminAccounts(list)) => Response::page(200, self.accounts_page(&me, &list)),
            other => self.problem(&me, "Cuentas", other),
        }
    }

    /// A page that couldn't be made: why, inside the usual frame.
    fn problem(&self, me: &Me, title: &str, reply: Result<AdminReply, String>) -> Response {
        let why = match reply {
            Ok(AdminReply::Failed { reason }) => capitalized(&reason),
            Ok(_) => "El servidor no conoce las consultas de los administradores (actualízalo).".to_string(),
            Err(e) => capitalized(&e),
        };
        let body = format!("<section class=card><h1>{}</h1><p class=\"notice failed\" role=alert>{}</p></section>", esc(title), esc(&why));
        Response::page(502, self.frame(me, title, "", &body))
    }

    fn message(&self, title: &str, text: &str) -> String {
        layout(
            title,
            &format!(
                "<main class=narrow>{LOGO_BLOCK}<section class=card><h1>{}</h1><p class=muted>{}</p><p><a class=button href=\"{}\">Volver al panel</a></p></section></main>",
                esc(title),
                esc(text),
                esc(&self.base())
            ),
        )
        .replace("{logo}", oauth::LOGO)
    }

    fn sign_in_page(&self, problem: Option<&str>) -> String {
        let problem = problem.map_or(String::new(), |p| format!("<p class=\"notice failed\" role=alert>{}</p>", esc(p)));
        layout(
            "Iniciar sesión",
            &format!(
                "<main class=narrow>{LOGO_BLOCK}<section class=card><h1>Administración de Kligma</h1><p class=muted>Inicia sesión con tu cuenta para ver todo el servidor, crear organizaciones y elegir sus dueños. Solo entran los administradores de este servidor.</p>{problem}<p><a class=\"button primary\" href=\"{}login\">Iniciar sesión</a></p></section></main>",
                esc(&self.base())
            ),
        )
        .replace("{logo}", oauth::LOGO)
    }

    /// A signed-in page: the header (sections, who, sign out), the notice, a breadcrumb and `body`.
    fn frame(&self, me: &Me, title: &str, crumbs: &str, body: &str) -> String {
        let base = esc(&self.base());
        let hidden = format!("<input type=hidden name=csrf value=\"{}\">", esc(me.csrf));
        let notice = me.notice.as_ref().map_or(String::new(), |(text, failed)| {
            let (class, role) = if *failed { ("failed", "alert") } else { ("ok", "status") };
            format!("<p class=\"notice {class}\" role={role}>{}</p>", esc(text))
        });
        let crumbs = if crumbs.is_empty() { String::new() } else { format!("<nav class=crumbs aria-label=\"Estás en\">{crumbs}</nav>") };
        // The logo goes in before any name is: a name holding `{logo}` stays text.
        let header = format!(
            "<header class=top><div class=brand>{}<span>Administración</span></div>\
<nav class=sections aria-label=Secciones><a href=\"{base}\">Resumen</a><a href=\"{base}accounts\">Cuentas</a></nav>\
<form method=post action=\"{base}logout\" class=who>{hidden}<span class=muted>{}</span><button type=submit>Cerrar sesión</button></form></header>",
            oauth::LOGO,
            esc(me.email)
        );
        layout(title, &format!("{header}<main>{crumbs}{notice}{body}</main>"))
    }

    fn hidden(me: &Me) -> String {
        format!("<input type=hidden name=csrf value=\"{}\">", esc(me.csrf))
    }

    fn overview_page(&self, me: &Me, o: &AdminOverview) -> String {
        let base = esc(&self.base());
        let hidden = Self::hidden(me);
        let tiles = format!(
            "<section class=tiles aria-label=\"El servidor en números\">{}{}{}{}{}{}</section>",
            tile("Organizaciones", &o.orgs.len().to_string(), ""),
            tile("Personas", &o.joined.to_string(), &format!("{} invitadas sin entrar", o.invited)),
            tile("Proyectos", &o.projects.to_string(), ""),
            tile("Archivos", &o.org_files.to_string(), &format!("en proyectos · {} en el servidor", o.files)),
            tile("Espacio", &size(o.bytes), "en disco"),
            tile("Habilidades", &o.skills.to_string(), ""),
        );
        let rows: String = if o.orgs.is_empty() {
            "<tr><td colspan=8 class=muted>Todavía no hay organizaciones. Crea la primera arriba.</td></tr>".into()
        } else {
            o.orgs.iter().take(MAX_ROWS).map(|r| org_row(r, &base)).collect()
        };
        let more = more_note(o.orgs.len());
        let activity = activity_table(o.activity.iter().map(|a| (&a.entry, Some((a.org.as_str(), a.org_name.as_str())))), &base, true);
        let body = format!(
            "{tiles}\
<section class=card><h1>Nueva organización</h1><p class=muted>Su dueño administra sus personas, proyectos, sistema de diseño y habilidades en Kligma. Queda como dueño la primera vez que inicia sesión con este correo, y le llega un aviso si el servidor envía correos.</p>\
<form method=post action=\"{base}orgs\" class=grid>{hidden}\
<label>Nombre<input name=name required maxlength=100 autocomplete=off></label>\
<label>Correo del dueño<input name=owner type=email required maxlength=254 autocomplete=off></label>\
<button type=submit class=primary>Crear organización</button></form></section>\
<section class=card><h2>Organizaciones <span class=muted>· {}</span></h2><div class=scroll><table><thead><tr><th scope=col>Nombre</th><th scope=col>Dueños</th><th scope=col class=num>Personas</th><th scope=col class=num>Proyectos</th><th scope=col class=num>Archivos</th><th scope=col class=num>Espacio</th><th scope=col>Sistema de diseño</th><th scope=col class=num>Habilidades</th></tr></thead><tbody>{rows}</tbody></table></div>{more}</section>\
<section class=card><h2>Actividad reciente</h2>{activity}</section>",
            plural(o.orgs.len(), "organización", "organizaciones"),
        );
        self.frame(me, "Resumen", "", &body)
    }

    fn org_page(&self, me: &Me, d: &AdminOrgDetail) -> String {
        let base = esc(&self.base());
        let hidden = Self::hidden(me);
        let s = &d.summary;
        let id = esc(&s.id);
        let name = esc(&s.name);
        let crumbs = format!("<a href=\"{base}\">Resumen</a> <span aria-hidden=true>›</span> <span aria-current=page>{name}</span>");
        let owners = if s.owners.is_empty() {
            "nadie".to_string()
        } else {
            s.owners
                .iter()
                .map(|e| if s.pending_owners.contains(e) { format!("{} (invitado)", esc(e)) } else { esc(e) })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let jump = "<nav class=jump aria-label=\"En esta página\"><a href=\"#personas\">Personas</a><a href=\"#proyectos\">Proyectos</a><a href=\"#archivos\">Archivos</a><a href=\"#grupos\">Grupos</a><a href=\"#sistema\">Sistema de diseño</a><a href=\"#habilidades\">Habilidades</a><a href=\"#actividad\">Actividad</a><a href=\"#acciones\">Acciones</a></nav>";
        let people: String = if d.members.is_empty() {
            "<tr><td colspan=5 class=muted>Nadie todavía.</td></tr>".into()
        } else {
            d.members
                .iter()
                .take(MAX_ROWS)
                .map(|m| {
                    let status = if m.member.pending { "<span class=tag>Invitado</span>" } else { "<span class=\"tag ok\">Inició sesión</span>" };
                    format!(
                        "<tr><th scope=row>{}<div class=muted>{}</div></th><td>{}</td><td>{status}</td><td>{}</td><td>{}</td></tr>",
                        esc(if m.member.name.trim().is_empty() { &m.member.email } else { &m.member.name }),
                        if m.member.name.trim().is_empty() { String::new() } else { esc(&m.member.email) },
                        role_es(m.member.role),
                        date(m.member.added),
                        esc(&m.by),
                    )
                })
                .collect()
        };
        let projects: String = if d.projects.is_empty() {
            "<tr><td colspan=4 class=muted>Todavía no hay proyectos.</td></tr>".into()
        } else {
            d.projects
                .iter()
                .take(MAX_ROWS)
                .map(|p| {
                    format!(
                        "<tr><th scope=row>{}</th><td>{}</td><td class=num>{}</td><td>{}</td></tr>",
                        esc(&p.name),
                        access_es(p.access),
                        p.files,
                        date(p.created)
                    )
                })
                .collect()
        };
        let files: String = if d.files.is_empty() {
            "<tr><td colspan=6 class=muted>Sus proyectos no tienen archivos todavía.</td></tr>".into()
        } else {
            d.files
                .iter()
                .take(MAX_ROWS)
                .map(|f| {
                    format!(
                        "<tr><th scope=row>{}</th><td>{}</td><td>{}</td><td class=num>{}</td><td>{}</td><td class=num>{}</td></tr>",
                        esc(&f.info.name),
                        esc(&f.project),
                        if f.owner.is_empty() { "—".into() } else { esc(&f.owner) },
                        size(f.info.bytes),
                        date_time(f.info.updated),
                        f.info.people,
                    )
                })
                .collect()
        };
        let groups: String = if d.groups.is_empty() {
            "<p class=muted>Sin grupos.</p>".into()
        } else {
            let rows: String = d
                .groups
                .iter()
                .take(MAX_ROWS)
                .map(|g| {
                    format!(
                        "<tr><th scope=row>{}</th><td>{}</td></tr>",
                        esc(&g.name),
                        if g.members.is_empty() { "—".into() } else { esc(&g.members.join(", ")) }
                    )
                })
                .collect();
            format!(
                "<div class=scroll><table><thead><tr><th scope=col>Grupo</th><th scope=col>Personas</th></tr></thead><tbody>{rows}</tbody></table></div>"
            )
        };
        let library = d.design.library.as_ref().map_or("<p class=muted>Sin biblioteca oficial.</p>".to_string(), |l| {
            let name = if l.name.is_empty() { "(archivo sin nombre)".to_string() } else { esc(&l.name) };
            let version = if l.version == 0 { "sin versión publicada".to_string() } else { format!("versión {}", l.version) };
            format!("<p><strong>{name}</strong> <span class=muted>· {version}</span></p>")
        });
        let docs = &d.design.docs;
        let link = if docs.url.starts_with("https://") {
            let label = if docs.label.trim().is_empty() { esc(&docs.url) } else { esc(&docs.label) };
            format!("<p><a href=\"{}\" rel=\"noopener noreferrer\">{label}</a></p>", esc(&docs.url))
        } else {
            "<p class=muted>Sin enlace a la documentación.</p>".to_string()
        };
        let guidelines = if docs.guidelines.trim().is_empty() {
            "<p class=muted>Sin pautas.</p>".to_string()
        } else {
            format!("<pre class=text>{}</pre>", esc(&docs.guidelines))
        };
        let skills: String = if d.skills.is_empty() {
            "<tr><td colspan=5 class=muted>Sin habilidades.</td></tr>".into()
        } else {
            d.skills
                .iter()
                .take(MAX_ROWS)
                .map(|k| {
                    format!(
                        "<tr><th scope=row><a href=\"{base}orgs/{id}/skills/{}\">{}</a><div class=muted>{}</div></th><td class=num>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                        esc(&k.id),
                        esc(&k.name),
                        esc(&k.description),
                        k.files.len() + 1,
                        if k.mappings { "Sí" } else { "—" },
                        esc(&k.by),
                        date(k.uploaded),
                    )
                })
                .collect()
        };
        let activity = activity_table(d.activity.iter().map(|e| (e, None)), &base, false);
        let body = format!(
            "<section class=card><h1>{name}</h1><p class=muted>Creada el {} · Dueños: {owners}</p>{jump}</section>\
<section class=card id=personas><h2>Personas <span class=muted>· {}</span></h2><div class=scroll><table><thead><tr><th scope=col>Persona</th><th scope=col>Rol</th><th scope=col>Estado</th><th scope=col>Agregada</th><th scope=col>Por</th></tr></thead><tbody>{people}</tbody></table></div>{}</section>\
<section class=card id=proyectos><h2>Proyectos <span class=muted>· {}</span></h2><div class=scroll><table><thead><tr><th scope=col>Proyecto</th><th scope=col>Los miembros pueden</th><th scope=col class=num>Archivos</th><th scope=col>Creado</th></tr></thead><tbody>{projects}</tbody></table></div></section>\
<section class=card id=archivos><h2>Archivos <span class=muted>· {}</span></h2><div class=scroll><table><thead><tr><th scope=col>Archivo</th><th scope=col>Proyecto</th><th scope=col>Dueño</th><th scope=col class=num>Tamaño</th><th scope=col>Último cambio</th><th scope=col class=num>Ahora dentro</th></tr></thead><tbody>{files}</tbody></table></div>{}</section>\
<section class=card id=grupos><h2>Grupos</h2>{groups}</section>\
<section class=card id=sistema><h2>Sistema de diseño</h2><h3>Biblioteca oficial</h3>{library}<h3>Documentación</h3>{link}<h3>Pautas para los agentes</h3>{guidelines}</section>\
<section class=card id=habilidades><h2>Habilidades <span class=muted>· {}</span></h2><div class=scroll><table><thead><tr><th scope=col>Habilidad</th><th scope=col class=num>Archivos</th><th scope=col>Mapeo de componentes</th><th scope=col>Subida por</th><th scope=col>Fecha</th></tr></thead><tbody>{skills}</tbody></table></div></section>\
<section class=card id=actividad><h2>Actividad</h2>{activity}</section>\
<section class=card id=acciones><h2>Acciones</h2>\
<form method=post action=\"{base}orgs/{id}/owner\" class=inline>{hidden}<label>Agregar un dueño (correo)<input name=email type=email required maxlength=254 autocomplete=off></label><button type=submit>Hacer dueño</button></form>\
<form method=post action=\"{base}orgs/{id}/delete\" class=\"inline danger-zone\">{hidden}<label class=check><input type=checkbox name=confirm value=yes required> Eliminar {name} para todos sus miembros; sus archivos siguen siendo de sus dueños</label><button type=submit class=danger>Eliminar organización</button></form></section>",
            date(s.created),
            d.members.len(),
            more_note(d.members.len()),
            d.projects.len(),
            d.files.len(),
            more_note(d.files.len()),
            d.skills.len(),
        );
        self.frame(me, &s.name, &crumbs, &body)
    }

    fn skill_page(&self, me: &Me, d: &AdminOrgDetail, k: &SkillInfo) -> String {
        let base = esc(&self.base());
        let org = esc(&d.summary.name);
        let crumbs = format!(
            "<a href=\"{base}\">Resumen</a> <span aria-hidden=true>›</span> <a href=\"{base}orgs/{}#habilidades\">{org}</a> <span aria-hidden=true>›</span> <span aria-current=page>{}</span>",
            esc(&d.summary.id),
            esc(&k.name)
        );
        let files = if k.files.is_empty() {
            "<p class=muted>Solo el SKILL.md.</p>".to_string()
        } else {
            format!("<ul class=files>{}</ul>", k.files.iter().map(|f| format!("<li><code>{}</code></li>", esc(f))).collect::<String>())
        };
        let skipped = if k.skipped.is_empty() {
            String::new()
        } else {
            format!("<p class=muted>Se omitieron (no son texto): {}</p>", esc(&k.skipped.join(", ")))
        };
        let body = format!(
            "<section class=card><h1>{}</h1><p class=muted>{}</p><p class=muted>Subida por {} el {} · Mapeo de componentes: {}</p></section>\
<section class=card><h2>Instrucciones (SKILL.md)</h2><pre class=text>{}</pre></section>\
<section class=card><h2>Otros archivos</h2>{files}{skipped}</section>",
            esc(&k.name),
            esc(&k.description),
            esc(&k.by),
            date(k.uploaded),
            if k.mappings { "sí" } else { "no" },
            esc(&k.instructions),
        );
        self.frame(me, &k.name, &crumbs, &body)
    }

    fn accounts_page(&self, me: &Me, list: &[AdminAccount]) -> String {
        let base = esc(&self.base());
        let crumbs = format!("<a href=\"{base}\">Resumen</a> <span aria-hidden=true>›</span> <span aria-current=page>Cuentas</span>");
        let rows: String = if list.is_empty() {
            "<tr><td colspan=4 class=muted>Todavía no hay nadie en ninguna organización.</td></tr>".into()
        } else {
            list.iter()
                .take(MAX_ROWS)
                .map(|a| {
                    let status = if a.joined { "<span class=\"tag ok\">Inició sesión</span>" } else { "<span class=tag>Solo invitada</span>" };
                    let orgs: String = a
                        .memberships
                        .iter()
                        .map(|m| {
                            let pending = if m.pending { " <span class=muted>(invitada)</span>" } else { "" };
                            format!("<li><a href=\"{base}orgs/{}\">{}</a> · {}{pending}</li>", esc(&m.org), esc(&m.org_name), role_es(m.role))
                        })
                        .collect();
                    format!(
                        "<tr><th scope=row>{}</th><td>{}</td><td>{status}</td><td><ul class=owners>{orgs}</ul></td></tr>",
                        esc(&a.email),
                        if a.name.trim().is_empty() { "—".into() } else { esc(&a.name) }
                    )
                })
                .collect()
        };
        let body = format!(
            "<section class=card><h1>Cuentas <span class=muted>· {}</span></h1><p class=muted>Todas las personas que están en alguna organización, con su rol en cada una. Quien solo fue invitado aún no ha iniciado sesión con ese correo.</p>\
<div class=scroll><table><thead><tr><th scope=col>Correo</th><th scope=col>Nombre</th><th scope=col>Estado</th><th scope=col>Organizaciones</th></tr></thead><tbody>{rows}</tbody></table></div>{}</section>",
            plural(list.len(), "persona", "personas"),
            more_note(list.len()),
        );
        self.frame(me, "Cuentas", &crumbs, &body)
    }
}

/// The signed-in person a page is made for: their address, their form token and the notice.
struct Me<'a> {
    email: &'a str,
    csrf: &'a str,
    notice: Notice,
}

/// What someone who isn't one of the server's administrators is told.
const NOT_ADMIN: &str = "This dashboard is for the server's administrators. Ask its operator to add your address to `superadmins`.";
const NOT_ADMIN_TEXT: &str = "Este panel es para los administradores del servidor. Pide a quien lo opera que agregue tu correo a `superadmins`.";

/// Most rows a table lists.
const MAX_ROWS: usize = 500;

/// Whether `s` can be an id in a path (organizations, skills): letters, digits, `-` and `_`.
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A line under a table that was cut at [`MAX_ROWS`].
fn more_note(n: usize) -> String {
    if n > MAX_ROWS { format!("<p class=muted>Se muestran {MAX_ROWS} de {n}.</p>") } else { String::new() }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

fn tile(label: &str, value: &str, note: &str) -> String {
    let note = if note.is_empty() { String::new() } else { format!("<span class=muted>{}</span>", esc(note)) };
    format!("<div class=tile><span class=label>{}</span><strong>{}</strong>{note}</div>", esc(label), esc(value))
}

/// One organization's row in the overview.
fn org_row(r: &AdminOrgRow, base: &str) -> String {
    let o = &r.summary;
    let owners: String = o
        .owners
        .iter()
        .map(|e| {
            let pending = if o.pending_owners.contains(e) { " <span class=tag>invitado</span>" } else { "" };
            format!("<li>{}{pending}</li>", esc(e))
        })
        .collect();
    format!(
        "<tr><th scope=row><a href=\"{base}orgs/{}\">{}</a><div class=muted>creada el {}</div></th><td><ul class=owners>{owners}</ul></td><td class=num>{}</td><td class=num>{}</td><td class=num>{}</td><td class=num>{}</td><td>{}</td><td class=num>{}</td></tr>",
        esc(&o.id),
        esc(&o.name),
        date(o.created),
        o.members,
        r.projects,
        r.files,
        size(r.bytes),
        if r.design { "Sí" } else { "—" },
        r.skills,
    )
}

/// What was done, newest first: when, who, what and (on the overview) where.
fn activity_table<'a>(entries: impl Iterator<Item = (&'a AuditEntry, Option<(&'a str, &'a str)>)>, base: &str, with_org: bool) -> String {
    let rows: String = entries
        .map(|(e, org)| {
            let place = match org {
                Some((id, name)) if !id.is_empty() && !name.is_empty() => format!("<td><a href=\"{base}orgs/{}\">{}</a></td>", esc(id), esc(name)),
                Some(_) => "<td>—</td>".to_string(),
                None => String::new(),
            };
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td>{place}<td>{}</td></tr>",
                date_time(e.at),
                esc(&e.by),
                esc(&action_es(&e.action)),
                if e.detail.is_empty() { "—".into() } else { esc(&e.detail) }
            )
        })
        .collect();
    if rows.is_empty() {
        return "<p class=muted>Nada todavía.</p>".into();
    }
    let org_head = if with_org { "<th scope=col>Organización</th>" } else { "" };
    format!(
        "<div class=scroll><table><thead><tr><th scope=col>Cuándo</th><th scope=col>Quién</th><th scope=col>Qué</th>{org_head}<th scope=col>Detalle</th></tr></thead><tbody>{rows}</tbody></table></div>"
    )
}

fn role_es(r: Role) -> &'static str {
    match r {
        Role::Owner => "Dueño",
        Role::Admin => "Admin",
        Role::Member => "Miembro",
        Role::Guest => "Invitado",
    }
}

fn access_es(a: Option<Access>) -> &'static str {
    match a {
        Some(Access::Edit) => "Editar",
        Some(Access::Comment) => "Comentar",
        Some(Access::View) => "Ver",
        None => "Nada",
    }
}

/// What a request of the audit log did, in words.
fn action_es(action: &str) -> String {
    match action {
        "publish" => "Publicó un archivo",
        "rename" => "Renombró un archivo",
        "remove" => "Quitó un archivo del servidor",
        "createLink" => "Creó un enlace",
        "revoke" => "Revocó un enlace",
        "createOrg" => "Creó la organización",
        "createOrgFor" => "Creó una organización para su dueño",
        "setOrgOwner" => "Agregó un dueño",
        "renameOrg" => "Renombró la organización",
        "invite" => "Invitó a alguien",
        "setRole" => "Cambió un rol",
        "removeMember" => "Quitó a alguien",
        "deleteOrg" => "Eliminó la organización",
        "createProject" => "Creó un proyecto",
        "updateProject" => "Cambió un proyecto",
        "deleteProject" => "Eliminó un proyecto",
        "moveFile" => "Movió un archivo",
        "shareWith" => "Compartió un archivo",
        "setGeneralAccess" => "Cambió el acceso general de un archivo",
        "transferFile" => "Transfirió un archivo",
        "createGroup" => "Creó un grupo",
        "setGroupMembers" => "Cambió un grupo",
        "deleteGroup" => "Eliminó un grupo",
        "shareWithGroup" => "Compartió un archivo con un grupo",
        "setOrgDesignSystem" => "Cambió el sistema de diseño",
        "uploadSkill" => "Subió una habilidad",
        "deleteSkill" => "Eliminó una habilidad",
        other => return other.to_string(),
    }
    .to_string()
}

/// A size on disk, as people read it.
fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64 / 1024.0;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if v < 10.0 { format!("{v:.1} {}", UNITS[unit]) } else { format!("{v:.0} {}", UNITS[unit]) }
}

/// A day (UTC), from seconds since 1970.
fn date(secs: u64) -> String {
    chrono::DateTime::from_timestamp(i64::try_from(secs).unwrap_or(0), 0).map_or("—".into(), |d| d.format("%Y-%m-%d").to_string())
}

/// A day and time (UTC), from seconds since 1970.
fn date_time(secs: u64) -> String {
    if secs == 0 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp(i64::try_from(secs).unwrap_or(0), 0).map_or("—".into(), |d| d.format("%Y-%m-%d %H:%M UTC").to_string())
}

const LOGO_BLOCK: &str = "<div class=brand-center>{logo}</div>";

/// A whole page: Kligma's colours, light or dark as the system is, and no script.
fn layout(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=es><head><meta charset=utf-8><meta name=viewport content=\"width=device-width, initial-scale=1\"><meta name=color-scheme content=\"light dark\"><meta name=robots content=noindex><title>{} · Administración de Kligma</title><style>{STYLE}</style></head><body>{body}</body></html>",
        esc(title)
    )
}

const STYLE: &str = concat!(
    ":root{--bg:#f5f6f8;--surface:#fff;--ink:#1a1d24;--muted:#5b5f69;--line:#d3d8e2;--violet:#6d3fe0;--violet-ink:#fff;--ok-bg:#e3f9f0;--ok:#05603f;--failed-bg:#fde8ea;--failed:#a4161a;--focus:#6d3fe0}",
    "@media (prefers-color-scheme:dark){:root{--bg:#0d0e11;--surface:#14161b;--ink:#f2f3f5;--muted:#a0a3ac;--line:#2b3039;--violet:#b9a2fb;--violet-ink:#0d0e11;--ok-bg:#0f2a20;--ok:#6ee7b7;--failed-bg:#2f1216;--failed:#f58f99;--focus:#b9a2fb}}",
    "*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.5 system-ui,-apple-system,\"Segoe UI\",sans-serif;-webkit-font-smoothing:antialiased}",
    "main{max-width:1120px;margin:0 auto;padding:8px 16px 48px;display:grid;gap:20px}main.narrow{max-width:440px;padding-top:12vh;text-align:center}",
    ".top{display:flex;align-items:center;gap:20px;flex-wrap:wrap;max-width:1120px;margin:0 auto;padding:16px}",
    ".brand{display:flex;align-items:center;gap:10px;font-weight:600}.brand .logo{height:36px;width:auto}.brand-center .logo{height:64px;width:auto;margin:0 auto 24px;display:block}",
    ".logo .i{fill:var(--ink)}.logo .v{fill:var(--violet)}",
    ".sections{display:flex;gap:4px;flex:1}.sections a,.jump a{color:var(--ink);text-decoration:none;font-weight:600;padding:6px 10px;border-radius:8px}.sections a:hover,.jump a:hover{background:var(--bg)}",
    ".who{display:flex;align-items:center;gap:12px;flex-wrap:wrap}",
    ".crumbs{font-size:14px;color:var(--muted)}.crumbs a{color:var(--violet);font-weight:600}",
    ".jump{display:flex;flex-wrap:wrap;gap:4px;margin-top:12px;border-top:1px solid var(--line);padding-top:12px}.jump a{color:var(--violet);font-size:14px}",
    ".card{background:var(--surface);border:1px solid var(--line);border-radius:12px;padding:24px;scroll-margin-top:16px}",
    "h1{font-size:20px;margin:0 0 6px;letter-spacing:-.01em}h2{font-size:17px;margin:0 0 12px}h3{font-size:14px;margin:16px 0 6px;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}.muted{color:var(--muted)}p{margin:0 0 12px}",
    ".tiles{display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:12px}.tile{background:var(--surface);border:1px solid var(--line);border-radius:12px;padding:16px;display:grid;gap:2px;align-content:start}.tile .label{font-size:13px;color:var(--muted);font-weight:600}.tile strong{font-size:26px;letter-spacing:-.02em}.tile .muted{font-size:13px}",
    "label{display:grid;gap:6px;font-weight:600;font-size:14px}input[type=email],input:not([type]){font:inherit;color:inherit;background:var(--bg);border:1px solid var(--line);border-radius:8px;padding:9px 11px;min-width:0}",
    ".signin{display:grid;gap:8px;text-align:left;margin-top:8px}.signin label{margin-top:6px}.signin input[type=text],.signin input[type=password]{font:inherit;color:inherit;background:var(--bg);border:1px solid var(--line);border-radius:8px;padding:10px 12px;min-width:0}.signin button{margin-top:10px}",
    ".grid{display:grid;grid-template-columns:1fr 1fr auto;gap:12px;align-items:end}@media (max-width:640px){.grid{grid-template-columns:1fr}.sections{flex-basis:100%}}",
    "button,.button{font:inherit;font-weight:600;border-radius:8px;padding:9px 14px;border:1px solid var(--line);background:var(--surface);color:var(--ink);cursor:pointer;text-decoration:none;display:inline-block}",
    ".primary{background:var(--violet);border-color:var(--violet);color:var(--violet-ink)}.danger{color:var(--failed);border-color:var(--failed)}",
    "a:focus-visible,button:focus-visible,.button:focus-visible,input:focus-visible,summary:focus-visible{outline:3px solid var(--focus);outline-offset:2px}",
    "a{color:var(--violet)}",
    ".notice{border-radius:8px;padding:10px 14px;margin:0}.notice.ok{background:var(--ok-bg);color:var(--ok)}.notice.failed{background:var(--failed-bg);color:var(--failed)}",
    ".scroll{overflow-x:auto}table{width:100%;border-collapse:collapse}th,td{text-align:left;vertical-align:top;padding:10px 8px;border-top:1px solid var(--line)}thead th{border-top:0;font-size:13px;color:var(--muted)}th[scope=row]{font-weight:600}.num{text-align:right;font-variant-numeric:tabular-nums}",
    ".owners,.files{list-style:none;margin:0;padding:0}.tag{font-size:12px;border:1px solid var(--line);border-radius:999px;padding:1px 8px;color:var(--muted);white-space:nowrap}.tag.ok{color:var(--ok);border-color:var(--ok)}",
    "pre.text{white-space:pre-wrap;word-break:break-word;background:var(--bg);border:1px solid var(--line);border-radius:8px;padding:12px;margin:0;font:13px/1.5 ui-monospace,SFMono-Regular,Menlo,monospace;max-height:70vh;overflow:auto}",
    ".inline{display:grid;gap:8px;margin-top:8px;max-width:420px}.danger-zone{margin-top:20px;padding-top:16px;border-top:1px solid var(--line)}.check{display:flex;gap:8px;font-weight:400}",
);

/// `s` as HTML text or an attribute's value.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// Whether two secrets are equal, in a time that doesn't depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// `https://host[:port]` of an address.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split('/').next()?;
    Some(format!("{scheme}://{host}"))
}

/// `bytes` random bytes as base64url.
fn random(bytes: usize) -> Result<String, String> {
    use base64::Engine as _;
    let mut b = vec![0u8; bytes];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).map_err(|_| "no randomness on this machine".to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b))
}

/// The headers every answer carries: no caching, no framing, no script.
fn security_headers(settings: &Settings) -> String {
    let issuer = origin_of(&settings.issuer).unwrap_or_default();
    format!(
        "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action 'self' {issuer}; frame-ancestors 'none'; base-uri 'none'\r\n\
Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: same-origin\r\n"
    )
}

/// Whether the dashboard is served over https (a plain http `admin_url` is only allowed on loopback).
fn secure(settings: &Settings) -> bool {
    !settings.url.trim().starts_with("http://")
}

fn write_response(sock: &mut TcpStream, res: &Response, settings: &Settings) {
    let reason = match res.status {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let mut head = format!("HTTP/1.1 {} {reason}\r\n{}", res.status, security_headers(settings));
    for (k, v) in &res.headers {
        // Values are the dashboard's own: none holds a line break, but never let one through.
        let mut v: String = v.chars().filter(|c| !c.is_control()).collect();
        if k == "Set-Cookie" && !secure(settings) {
            // Browsers don't keep a `Secure` (or `__Host-`) cookie from a plain http page, so a
            // dashboard on this machine without TLS (loopback admin_url) sets plain ones.
            v = v.trim_start_matches("__Host-").replace("; Secure", "");
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", res.body.len()));
    let _ = sock.write_all(head.as_bytes()).and_then(|()| sock.write_all(res.body.as_bytes()));
}

/// Read one request whole, within [`READ_WAIT`] and [`MAX_REQUEST`] bytes.
fn read_request(sock: &mut TcpStream) -> Option<Request> {
    sock.set_read_timeout(Some(READ_WAIT)).ok()?;
    let until = Instant::now() + READ_WAIT;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_REQUEST || Instant::now() > until {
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
    let mut length = 0usize;
    let mut cookies = Vec::new();
    let mut origin = None;
    let mut forwarded: Option<String> = None;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = v.parse().ok()?,
            "cookie" => cookies.extend(v.split(';').filter_map(|c| c.trim().split_once('=')).map(|(k, v)| (k.to_string(), v.to_string()))),
            "origin" => origin = Some(v.to_string()),
            "x-forwarded-for" => forwarded = Some(v.to_string()),
            _ => {}
        }
    }
    if length > MAX_REQUEST {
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
    // Behind the proxy on this machine the connection is the proxy's: the address it adds last is
    // the client's. From anywhere else the header is the client's own word, so it isn't taken.
    let peer = sock.peer_addr().ok().map(|a| a.ip());
    let client = match (peer, forwarded) {
        (Some(p), Some(f)) if p.is_loopback() => f.rsplit(',').next().and_then(|a| a.trim().parse().ok()).or(Some(p)),
        (p, _) => p,
    };
    Some(Request { method, path: http::decode(path), query: pairs(query), form: pairs(&String::from_utf8_lossy(&body)), cookies, origin, client })
}

/// The pairs of a query or a form body (`+` is a space).
pub fn pairs(text: &str) -> Vec<(String, String)> {
    text.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| kv.split_once('=').unwrap_or((kv, "")))
        .map(|(k, v)| (http::decode(&k.replace('+', " ")), http::decode(&v.replace('+', " "))))
        .collect()
}
