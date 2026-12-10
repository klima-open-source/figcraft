//! The admin dashboard: a web page where the server's administrators (`superadmins`) see every
//! organization, make one for its owner, give one another owner and delete one. It listens on
//! `admin_listen`, behind the reverse proxy that serves `admin_url`, and signs people in with the
//! server's identity provider (OAuth with PKCE, as a public client registered once).
//!
//! The page is server-rendered HTML with no script. It holds no power of its own: every change is
//! asked of the server's own hub on an account connection with the person's access token, so the
//! server checks the token, refuses whoever isn't an administrator and records what was done, as
//! for the app. Sessions live in memory (a restart signs everyone out) and end with the token.
//!
//! Requests are read here rather than with an HTTP library: a few small forms, each request read
//! whole within a few seconds and capped in size, one connection at a time per thread, at most
//! [`MAX_CONNECTIONS`] at once.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use figcraft_collab::message::{Admin, AdminReply, OrgSummary};
use figcraft_collab_net::invite::Endpoint;
use figcraft_collab_net::{NetLimits, http, manage, oauth};
use serde::{Deserialize, Serialize};

/// The session cookie: only over https, never read by a page, never sent from another site.
pub const COOKIE: &str = "__Host-kligma_admin";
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
    pub issuer: String,
    pub resource: String,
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

    fn with_cookie(mut self, value: &str, max_age: u64) -> Response {
        self.headers.push(("Set-Cookie".into(), format!("{COOKIE}={value}; Path=/; Max-Age={max_age}; Secure; HttpOnly; SameSite=Strict")));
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
    /// Sign-ins under way at the provider: their state, and the verifier and start.
    pending: HashMap<String, (String, Instant)>,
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
                        if let Some(req) = read_request(&mut sock) {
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
        let Some(route) = req.path.strip_prefix(&base) else { return Response::page(404, self.message("Not found", "There's nothing here.")) };
        let sid = req.cookie(COOKIE).map(str::to_string);
        match (req.method.as_str(), route) {
            ("GET", "") => match sid.as_deref().and_then(|s| self.session(s)) {
                Some((email, csrf, notice)) => self.home(sid.as_deref().unwrap_or_default(), &email, &csrf, notice),
                None => Response::page(200, self.sign_in_page(None)),
            },
            ("GET", "login") => self.login(),
            ("GET", "callback") => self.callback(req),
            ("POST", action) => {
                let Some(sid) = sid else { return Response::redirect(&base) };
                if !self.same_origin(req) || !self.csrf_ok(&sid, req.field("csrf")) {
                    return Response::page(403, self.message("This form expired", "Go back to the dashboard and try again."));
                }
                if action == "logout" {
                    self.lock().sessions.remove(&sid);
                    return Response::redirect(&base).with_cookie("", 0);
                }
                self.act(&sid, action, req);
                Response::redirect(&base)
            }
            _ => Response::page(404, self.message("Not found", "There's nothing here.")),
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
            return Err("your sign-in has ended: sign in again".into());
        }
        replies.into_iter().next().ok_or_else(|| "the server gave no answer".into())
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

    fn login(&self) -> Response {
        let started = oauth::provider(&self.settings.issuer).and_then(|p| {
            let client = self.client_id(&p)?;
            oauth::start_web(&p, &client, &self.redirect_uri(), &self.settings.resource)
        });
        let start = match started {
            Ok(s) => s,
            Err(e) => {
                log::warn!("dashboard: can't start a sign-in: {e}");
                return Response::page(502, self.sign_in_page(Some("The sign-in provider can't be reached now. Try again in a moment.")));
            }
        };
        let mut st = self.lock();
        let now = Instant::now();
        st.pending.retain(|_, (_, at)| now.duration_since(*at) < PENDING_WAIT);
        if st.pending.len() >= MAX_PENDING {
            return Response::page(503, self.sign_in_page(Some("Too many sign-ins are under way. Try again in a few minutes.")));
        }
        st.pending.insert(start.state.clone(), (start.verifier, now));
        Response::redirect(&start.url)
    }

    fn callback(&self, req: &Request) -> Response {
        let failed = |text: &str| Response::page(400, self.sign_in_page(Some(text)));
        let Some(state) = req.param("state") else { return failed("The sign-in didn't finish. Try again.") };
        let Some((verifier, at)) = self.lock().pending.remove(state) else { return failed("This sign-in expired. Try again.") };
        if at.elapsed() >= PENDING_WAIT {
            return failed("This sign-in expired. Try again.");
        }
        if req.param("error").is_some() {
            return failed("The sign-in was refused.");
        }
        let Some(code) = req.param("code").filter(|c| !c.is_empty()) else { return failed("The sign-in didn't finish. Try again.") };
        let tokens = oauth::provider(&self.settings.issuer).and_then(|p| {
            let client = self.client_id(&p)?;
            oauth::finish_web(&p, &client, &self.redirect_uri(), code, &verifier, &self.settings.resource)
        });
        let tokens = match tokens {
            Ok(t) => t,
            Err(e) => {
                log::warn!("dashboard: a sign-in couldn't be finished: {e}");
                return failed("The sign-in couldn't be finished. Try again.");
            }
        };
        match self.sign_in_with_token(&tokens.access, tokens.expires_in) {
            Ok(sid) => {
                let age = tokens.expires_in.clamp(60, MAX_SESSION.as_secs());
                Response::redirect(&self.base()).with_cookie(&sid, age)
            }
            Err(e) if e == NOT_ADMIN => Response::page(403, self.message("Not an administrator", NOT_ADMIN)),
            Err(e) => {
                log::warn!("dashboard: a sign-in wasn't taken: {e}");
                failed("The server didn't take the sign-in. Try again.")
            }
        }
    }

    /// Do a form's change, and note what came of it for the next page.
    fn act(&self, sid: &str, action: &str, req: &Request) {
        let Some(token) = self.token(sid) else { return };
        let parts: Vec<&str> = action.split('/').collect();
        let (request, done) = match parts.as_slice() {
            ["orgs"] => {
                let (name, owner) = (req.field("name").trim(), req.field("owner").trim());
                (Admin::CreateOrgFor { name: name.into(), owner: owner.into() }, format!("Created {name}; {owner} is its owner."))
            }
            ["orgs", org, "owner"] => {
                let email = req.field("email").trim();
                (Admin::SetOrgOwner { org: (*org).into(), email: email.into() }, format!("{email} is an owner now."))
            }
            ["orgs", org, "delete"] => {
                if req.field("confirm") != "yes" {
                    self.notice(sid, "Tick the box to confirm the deletion.".into(), true);
                    return;
                }
                (Admin::DeleteOrg { org: (*org).into() }, "The organization was deleted.".into())
            }
            _ => {
                self.notice(sid, "That isn't something the dashboard does.".into(), true);
                return;
            }
        };
        match self.ask(&token, request) {
            Ok(AdminReply::Failed { reason }) => self.notice(sid, capitalized(&reason), true),
            Ok(_) => self.notice(sid, done, false),
            Err(e) => self.notice(sid, capitalized(&e), true),
        }
    }

    fn home(&self, sid: &str, email: &str, csrf: &str, notice: Notice) -> Response {
        let Some(token) = self.token(sid) else { return Response::page(200, self.sign_in_page(None)) };
        let (orgs, problem) = match self.ask(&token, Admin::AllOrgs) {
            Ok(AdminReply::AllOrgs(list)) => (list, None),
            Ok(AdminReply::Failed { reason }) => (Vec::new(), Some(capitalized(&reason))),
            Ok(_) => (Vec::new(), Some("The server doesn't know the administrators' requests (update it).".to_string())),
            Err(e) => (Vec::new(), Some(capitalized(&e))),
        };
        let notice = notice.or(problem.map(|p| (p, true)));
        Response::page(200, self.orgs_page(email, csrf, &orgs, notice))
    }

    fn message(&self, title: &str, text: &str) -> String {
        layout(title, &format!("<main class=narrow>{LOGO_BLOCK}<section class=card><h1>{}</h1><p class=muted>{}</p><p><a class=button href=\"{}\">Back to the dashboard</a></p></section></main>", esc(title), esc(text), esc(&self.base())))
            .replace("{logo}", oauth::LOGO)
    }

    fn sign_in_page(&self, problem: Option<&str>) -> String {
        let problem = problem.map_or(String::new(), |p| format!("<p class=\"notice failed\" role=alert>{}</p>", esc(p)));
        layout(
            "Sign in",
            &format!(
                "<main class=narrow>{LOGO_BLOCK}<section class=card><h1>Organizations admin</h1><p class=muted>Sign in with your account to make organizations and choose their owners. Only this server's administrators can enter.</p>{problem}<p><a class=\"button primary\" href=\"{}login\">Sign in</a></p></section></main>",
                esc(&self.base())
            ),
        )
        .replace("{logo}", oauth::LOGO)
    }

    fn orgs_page(&self, email: &str, csrf: &str, orgs: &[OrgSummary], notice: Notice) -> String {
        let base = esc(&self.base());
        let csrf = esc(csrf);
        let hidden = format!("<input type=hidden name=csrf value=\"{csrf}\">");
        let notice = notice.map_or(String::new(), |(text, failed)| {
            let (class, role) = if failed { ("failed", "alert") } else { ("ok", "status") };
            format!("<p class=\"notice {class}\" role={role}>{}</p>", esc(&text))
        });
        let rows: String = if orgs.is_empty() {
            "<tr><td colspan=4 class=muted>No organizations yet.</td></tr>".into()
        } else {
            orgs.iter().map(|o| org_row(o, &base, &hidden)).collect()
        };
        let count = match orgs.len() {
            1 => "1 organization".to_string(),
            n => format!("{n} organizations"),
        };
        layout(
            "Organizations",
            &format!(
                "<header class=top><div class=brand>{{logo}}<span>Admin</span></div><form method=post action=\"{base}logout\" class=who>{hidden}<span class=muted>{}</span><button type=submit>Sign out</button></form></header>\
<main>{notice}\
<section class=card><h1>New organization</h1><p class=muted>Its owner manages its people and projects in Kligma. They become owner the first time they sign in with this address, and get an email when the server sends them.</p>\
<form method=post action=\"{base}orgs\" class=grid>{hidden}\
<label>Name<input name=name required maxlength=100 autocomplete=off></label>\
<label>Owner's email<input name=owner type=email required maxlength=254 autocomplete=off></label>\
<button type=submit class=primary>Create organization</button></form></section>\
<section class=card><h2>Organizations <span class=muted>· {count}</span></h2><div class=scroll><table><thead><tr><th scope=col>Name</th><th scope=col>Owners</th><th scope=col>Members</th><th scope=col>Manage</th></tr></thead><tbody>{rows}</tbody></table></div></section>\
</main>",
                esc(email)
            ),
        )
        .replace("{logo}", oauth::LOGO)
    }
}

/// What someone who isn't one of the server's administrators is told.
const NOT_ADMIN: &str = "This dashboard is for the server's administrators. Ask its operator to add your address to `superadmins`.";

/// One organization's row: its owners, and forms to add an owner and to delete it.
fn org_row(o: &OrgSummary, base: &str, hidden: &str) -> String {
    let id = esc(&o.id);
    let owners: String = o
        .owners
        .iter()
        .map(|e| {
            let pending = if o.pending_owners.contains(e) { " <span class=tag>invited</span>" } else { "" };
            format!("<li>{}{pending}</li>", esc(e))
        })
        .collect();
    let created =
        chrono::DateTime::from_timestamp(i64::try_from(o.created).unwrap_or(0), 0).map_or(String::new(), |d| d.format("%Y-%m-%d").to_string());
    format!(
        "<tr><th scope=row>{name}<div class=muted>created {created}</div></th><td><ul class=owners>{owners}</ul></td><td>{members}</td><td>\
<details><summary>Add an owner</summary><form method=post action=\"{base}orgs/{id}/owner\" class=inline>{hidden}<label>Email<input name=email type=email required maxlength=254 autocomplete=off></label><button type=submit>Make owner</button></form></details>\
<details><summary>Delete</summary><form method=post action=\"{base}orgs/{id}/delete\" class=inline>{hidden}<label class=check><input type=checkbox name=confirm value=yes required> Delete {name} for everyone in it; its files stay their owners'</label><button type=submit class=danger>Delete organization</button></form></details>\
</td></tr>",
        name = esc(&o.name),
        members = o.members,
    )
}

const LOGO_BLOCK: &str = "<div class=brand-center>{logo}</div>";

/// A whole page: Kligma's colours, light or dark as the system is, and no script.
fn layout(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width, initial-scale=1\"><meta name=color-scheme content=\"light dark\"><meta name=robots content=noindex><title>{} · Kligma admin</title><style>{STYLE}</style></head><body>{body}</body></html>",
        esc(title)
    )
}

const STYLE: &str = concat!(
    ":root{--bg:#f5f6f8;--surface:#fff;--ink:#1a1d24;--muted:#5b5f69;--line:#d3d8e2;--violet:#7c4dee;--violet-ink:#fff;--ok-bg:#e3f9f0;--ok:#05603f;--failed-bg:#fde8ea;--failed:#a4161a;--focus:#7c4dee}",
    "@media (prefers-color-scheme:dark){:root{--bg:#0d0e11;--surface:#14161b;--ink:#f2f3f5;--muted:#a0a3ac;--line:#2b3039;--violet:#a78bfa;--violet-ink:#0d0e11;--ok-bg:#0f2a20;--ok:#6ee7b7;--failed-bg:#2f1216;--failed:#f58f99;--focus:#a78bfa}}",
    "*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.5 system-ui,-apple-system,\"Segoe UI\",sans-serif;-webkit-font-smoothing:antialiased}",
    "main{max-width:960px;margin:0 auto;padding:24px 16px 48px;display:grid;gap:20px}main.narrow{max-width:420px;padding-top:12vh;text-align:center}",
    ".top{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;max-width:960px;margin:0 auto;padding:16px}",
    ".brand{display:flex;align-items:center;gap:10px;font-weight:600}.brand .logo{height:36px;width:auto}.brand-center .logo{height:64px;width:auto;margin:0 auto 24px;display:block}",
    ".logo .i{fill:var(--ink)}.logo .v{fill:var(--violet)}",
    ".who{display:flex;align-items:center;gap:12px;flex-wrap:wrap}",
    ".card{background:var(--surface);border:1px solid var(--line);border-radius:12px;padding:24px}",
    "h1{font-size:20px;margin:0 0 6px;letter-spacing:-.01em}h2{font-size:17px;margin:0 0 12px}.muted{color:var(--muted)}p{margin:0 0 16px}",
    "label{display:grid;gap:6px;font-weight:600;font-size:14px}input[type=email],input:not([type]){font:inherit;color:inherit;background:var(--bg);border:1px solid var(--line);border-radius:8px;padding:9px 11px;min-width:0}",
    ".grid{display:grid;grid-template-columns:1fr 1fr auto;gap:12px;align-items:end}@media (max-width:640px){.grid{grid-template-columns:1fr}}",
    "button,.button{font:inherit;font-weight:600;border-radius:8px;padding:9px 14px;border:1px solid var(--line);background:var(--surface);color:var(--ink);cursor:pointer;text-decoration:none;display:inline-block}",
    ".primary{background:var(--violet);border-color:var(--violet);color:var(--violet-ink)}.danger{color:var(--failed);border-color:var(--failed)}",
    "button:focus-visible,.button:focus-visible,input:focus-visible,summary:focus-visible{outline:3px solid var(--focus);outline-offset:2px}",
    ".notice{border-radius:8px;padding:10px 14px;margin:0}.notice.ok{background:var(--ok-bg);color:var(--ok)}.notice.failed{background:var(--failed-bg);color:var(--failed)}",
    ".scroll{overflow-x:auto}table{width:100%;border-collapse:collapse}th,td{text-align:left;vertical-align:top;padding:12px 8px;border-top:1px solid var(--line)}thead th{border-top:0;font-size:13px;color:var(--muted)}",
    ".owners{list-style:none;margin:0;padding:0}.tag{font-size:12px;border:1px solid var(--line);border-radius:999px;padding:1px 8px;color:var(--muted)}",
    "details{margin-bottom:6px}summary{cursor:pointer;color:var(--violet);font-weight:600}.inline{display:grid;gap:8px;margin-top:8px;max-width:320px}.check{display:flex;gap:8px;font-weight:400}",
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
Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n"
    )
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
        let v: String = v.chars().filter(|c| !c.is_control()).collect();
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
    for line in lines {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = v.parse().ok()?,
            "cookie" => cookies.extend(v.split(';').filter_map(|c| c.trim().split_once('=')).map(|(k, v)| (k.to_string(), v.to_string()))),
            "origin" => origin = Some(v.to_string()),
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
    Some(Request { method, path: http::decode(path), query: pairs(query), form: pairs(&String::from_utf8_lossy(&body)), cookies, origin })
}

/// The pairs of a query or a form body (`+` is a space).
pub fn pairs(text: &str) -> Vec<(String, String)> {
    text.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| kv.split_once('=').unwrap_or((kv, "")))
        .map(|(k, v)| (http::decode(&k.replace('+', " ")), http::decode(&v.replace('+', " "))))
        .collect()
}
