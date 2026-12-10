//! Signing in with an email address and a password, end to end, against a sign-in service on this
//! machine (its login, who-is-this and users API, as the Unergy auth service answers them): the app
//! signs in there, the server asks the service who the token is (once, then keeps it), and people
//! invited from outside the workspace domains get an account made with the server's API key.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use figcraft_collab_net::NetLink;
use figcraft_engine::Session;
use serde_json::{Value, json};

use crate::provision::{Outcome, ProvisionConfig, Provisioner, provision};
use crate::test_util::{TempDir, config, quick};

const KEY: &str = "provision-key-for-tests";

/// One request the service got.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    api_key: String,
    body: Value,
}

/// What the service remembers.
#[derive(Default)]
struct Auth {
    seen: Vec<Seen>,
    /// The access token it gave, and who-is-this questions about it.
    access: String,
    who_asked: u32,
    /// Answers to give first, by path (status, body), before the usual ones.
    script: HashMap<String, VecDeque<(u16, Value)>>,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// A token shaped as the service signs it (HS256: the server can't check it by itself).
fn hs256_token(sub: u64) -> String {
    let h = URL_SAFE_NO_PAD.encode(json!({"alg": "HS256", "typ": "JWT"}).to_string());
    let p = URL_SAFE_NO_PAD.encode(json!({"user_id": sub, "exp": now() + 3600, "jti": "x"}).to_string());
    format!("{h}.{p}.c2lnbmF0dXJl")
}

/// Start the service on a free loopback port: its address and its memory.
fn service() -> (String, Arc<Mutex<Auth>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let state = Arc::new(Mutex::new(Auth::default()));
    let st = state.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming().flatten() {
            serve(sock, &st);
        }
    });
    (base, state)
}

fn serve(mut sock: TcpStream, st: &Mutex<Auth>) {
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = sock.read(&mut buf).unwrap_or(0);
        raw.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&raw).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let len = text.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()));
            if raw.len() >= end + 4 + len.unwrap_or(0) || n == 0 {
                break;
            }
        } else if n == 0 {
            return;
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let mut first = head.lines().next().unwrap().split(' ');
    let (method, target) = (first.next().unwrap().to_string(), first.next().unwrap().to_string());
    let header = |name: &str| {
        head.lines()
            .skip(1)
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
            .unwrap_or_default()
    };
    let path = target.split('?').next().unwrap().to_string();
    let json_body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let mut s = st.lock().unwrap();
    s.seen.push(Seen { method: method.clone(), path: path.clone(), api_key: header("x-api-key"), body: json_body.clone() });
    let scripted = s.script.get_mut(&path).and_then(VecDeque::pop_front);
    let (status, answer) = match (scripted, method.as_str(), path.as_str()) {
        (Some(a), _, _) => a,
        (None, "POST", "/auth/login/") => {
            let who = json_body["email"].as_str().or(json_body["username"].as_str()).unwrap_or_default();
            if who == "ada@ext.test" && json_body["password"] == "s3cret" {
                s.access = hs256_token(7);
                (200, json!({"access": s.access, "refresh": "refresh-0", "user": {"pk": 7}}))
            } else {
                (400, json!({"non_field_errors": ["Unable to log in with provided credentials."]}))
            }
        }
        (None, "GET", "/auth/user/") => {
            s.who_asked += 1;
            if !s.access.is_empty() && header("authorization") == format!("Bearer {}", s.access) {
                (200, json!({"pk": 7, "username": "ada@ext.test", "email": "Ada@Ext.test", "first_name": "Ada", "last_name": "Lovelace"}))
            } else {
                (401, json!({"detail": "Given token not valid for any token type"}))
            }
        }
        (None, "GET", "/permissions/users/exists/") => (200, json!({"exists": false, "user": null})),
        (None, "POST", "/permissions/users/") if header("x-api-key") == KEY => (201, json!({"id": 9, "username": json_body["username"]})),
        (None, "POST", "/permissions/users/") => (401, json!({"detail": "bad key"})),
        _ => (404, json!({})),
    };
    let body = answer.to_string();
    let _ =
        write!(sock, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

fn provision_config(base: &str) -> ProvisionConfig {
    ProvisionConfig {
        base: base.to_string(),
        key: KEY.into(),
        roles: vec!["kligma".into()],
        workspace_domains: vec!["unergy.io".into()],
        retry_after: Duration::from_millis(10),
    }
}

fn ex(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

#[test]
fn the_app_signs_in_with_a_password_and_invited_outsiders_get_an_account() {
    let (base, auth) = service();
    let dir = TempDir::new("password-sign-in");
    let mut cfg = config(dir.path());
    cfg.accounts_password_base = base.clone();
    let (done, outcomes) = channel();
    let provisioner = Provisioner::start(provision_config(&base), Some(done));
    let server = crate::start_full(&cfg, None, None, Some(provisioner)).unwrap();
    let url = format!("ws://{}/", server.addr());

    let mut a = Session::new();
    a.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_guest_config(quick)));
    let methods = ex(&mut a, "account.methods", json!({"server": url}));
    assert_eq!((methods["password"].as_bool(), methods["provider"].as_bool()), (Some(true), Some(false)), "{methods}");
    assert!(methods["choosePassword"].as_str().unwrap().starts_with(&base), "the service's own page: {methods}");
    assert!(a.execute("account.signIn", &json!({"server": url})).is_err(), "no identity provider to open in the browser");

    let wrong = a.execute("account.signInPassword", &json!({"server": url, "email": "ada@ext.test", "password": "nope"})).unwrap_err().to_string();
    assert!(!wrong.contains("nope"), "the password isn't echoed: {wrong}");
    let signed = ex(&mut a, "account.signInPassword", json!({"server": url, "email": "ada@ext.test", "password": "s3cret"}));
    assert_eq!(signed["account"]["email"], "ada@ext.test", "the address in lower case");
    assert_eq!(signed["account"]["how"], "password");
    assert_eq!(signed["account"]["name"], "Ada Lovelace");
    assert!(!signed.to_string().contains("s3cret"), "the password is in no result");
    assert!(!format!("{:?}", a.prefs).contains("refresh-0"), "the refresh token isn't in debug output");
    assert!(auth.lock().unwrap().seen.iter().all(|s| s.path != "/auth/login/" || s.method == "POST"));

    // The server asked the service who the token is once, then kept the answer.
    let asked = auth.lock().unwrap().who_asked;
    ex(&mut a, "account.files", json!({"server": url}));
    ex(&mut a, "account.files", json!({"server": url}));
    assert_eq!(auth.lock().unwrap().who_asked, asked, "kept, not asked again");

    // Invited from outside the workspace: an account is made (no password set or mailed); from
    // inside it: none.
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Aliados"}));
    ex(&mut a, "org.invite", json!({"server": url, "org": org["org"], "email": "bob@unergy.io", "role": "member"}));
    ex(&mut a, "org.invite", json!({"server": url, "org": org["org"], "email": "Carla@Aliado.test", "role": "member"}));
    let (email, outcome) = outcomes.recv_timeout(Duration::from_secs(10)).expect("an account was asked for");
    assert_eq!((email.as_str(), outcome), ("carla@aliado.test", Outcome::Created), "only the outsider, first");
    let made = auth.lock().unwrap().seen.iter().find(|s| s.method == "POST" && s.path == "/permissions/users/").cloned().unwrap();
    assert_eq!(made.api_key, KEY);
    assert_eq!(made.body["email"], "carla@aliado.test");
    assert_eq!((made.body["send_email"].as_bool(), made.body["roles"].clone()), (Some(false), json!(["kligma"])));
    assert_eq!(made.body["owner_permissions"], json!([]));
    assert!(!auth.lock().unwrap().seen.iter().any(|s| s.body.to_string().contains("bob@unergy.io")), "the workspace's people aren't asked about");

    let out = ex(&mut a, "account.signOut", json!({"server": url}));
    assert_eq!(out["wasSignedIn"], true);
    assert!(a.execute("account.files", &json!({"server": url})).is_err(), "signed out");
}

#[test]
fn a_token_the_service_doesnt_know_is_refused() {
    let (base, _auth) = service();
    let dir = TempDir::new("password-bad-token");
    let mut cfg = config(dir.path());
    cfg.accounts_password_base = base;
    let server = crate::start_with(&cfg, None).unwrap();
    let endpoint = figcraft_collab_net::Endpoint { host: server.addr().to_string(), path: "/".into(), secure: false, cert: None };
    let limits = cfg.net();
    let refused = figcraft_collab_net::manage::account(&endpoint, &hs256_token(99), vec![], &limits, Duration::from_secs(5)).unwrap_err();
    assert!(refused.contains("sign in again"), "{refused}");
    let (info, _) = figcraft_collab_net::manage::account(&endpoint, "", vec![], &limits, Duration::from_secs(5)).unwrap();
    assert!(!info.password.is_empty(), "the server says where people sign in with a password");
}

#[test]
fn making_an_account_tries_again_after_a_server_error_but_not_after_a_refusal() {
    let (base, auth) = service();
    let cfg = provision_config(&base);
    auth.lock().unwrap().script.insert("/permissions/users/exists/".into(), VecDeque::from([(503, json!({}))]));
    assert_eq!(provision(&cfg, "dan@aliado.test"), Outcome::Created);
    let asked = |a: &Auth, path: &str| a.seen.iter().filter(|s| s.path == path).count();
    assert_eq!(asked(&auth.lock().unwrap(), "/permissions/users/exists/"), 2, "a 503 is tried again");

    let (base, auth) = service();
    let cfg = ProvisionConfig { key: "a-wrong-key".into(), ..provision_config(&base) };
    assert_eq!(provision(&cfg, "eve@aliado.test"), Outcome::Failed);
    assert_eq!(asked(&auth.lock().unwrap(), "/permissions/users/"), 1, "a refusal isn't");

    let (base, auth) = service();
    auth.lock().unwrap().script.insert("/permissions/users/exists/".into(), VecDeque::from([(200, json!({"exists": true}))]));
    assert_eq!(provision(&provision_config(&base), "fay@aliado.test"), Outcome::Exists);
    assert_eq!(asked(&auth.lock().unwrap(), "/permissions/users/"), 0, "someone known gets no new account");
}

#[test]
fn the_api_key_is_never_shown() {
    let cfg = crate::config::Config {
        accounts_password_base: "https://auth.example.test".into(),
        accounts_provision_key: crate::config::Secret(KEY.into()),
        ..Default::default()
    };
    let provision = cfg.provision().unwrap().unwrap();
    assert!(!format!("{cfg:?}").contains(KEY) && !format!("{provision:?}").contains(KEY));
    let plain = crate::config::Config { accounts_password_base: "http://auth.example.test".into(), ..Default::default() };
    assert!(plain.check().is_err(), "a password sign-in service is reached over https");
}

#[test]
fn an_outsiders_invitation_says_where_to_choose_a_password() {
    use crate::mail::{MailConfig, Notice};
    let cfg = MailConfig {
        smtp: "smtps://mail.example.test".into(),
        user: String::new(),
        password: String::new(),
        from: "Kligma <kligma@example.test>".into(),
        app_url: String::new(),
        invite_subject: crate::mail::INVITE_SUBJECT.into(),
        invite_body: crate::mail::INVITE_BODY.into(),
        share_subject: crate::mail::SHARE_SUBJECT.into(),
        share_body: crate::mail::SHARE_BODY.into(),
        password_link: "https://auth.example.test/accounts/password/reset/".into(),
        workspace_domains: vec!["unergy.io".into()],
    };
    let by = figcraft_collab::message::Account { id: "1".into(), email: "ada@unergy.io".into(), name: "Ada".into() };
    let notice = Notice::Invite { org: "Aliados".into(), role: figcraft_collab::message::Role::Member };
    let outside = notice.mail(&cfg, &by, "carla@aliado.test");
    assert!(outside.body.contains(&cfg.password_link) && outside.body.contains("carla@aliado.test"), "{}", outside.body);
    let inside = notice.mail(&cfg, &by, "bob@unergy.io");
    assert!(!inside.body.contains(&cfg.password_link), "{}", inside.body);
}
