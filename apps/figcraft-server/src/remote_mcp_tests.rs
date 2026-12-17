//! The remote MCP server end to end: an assistant registers, the person signs in on its page with
//! their password at a sign-in service on this machine, and the assistant designs live in the
//! files that person may open, no more.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::remote_mcp::session::Hub;
use crate::remote_mcp::{RemoteMcp, Request, Response, Settings};
use crate::test_util::{TempDir, config, pump, session};

const URL: &str = "http://127.0.0.1:9/mcp";
const REDIRECT: &str = "https://assistant.example.test/callback";
const VERIFIER: &str = "a-verifier-of-at-least-forty-three-characters-0123456789";

/// The people the sign-in service knows: (email, password, id).
const PEOPLE: &[(&str, &str, u64)] = &[("ada@ext.test", "s3cret", 7), ("bob@ext.test", "b0b-pass", 8)];

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// A sign-in service on a free loopback port (login, who-is-this, refresh), as the Unergy auth
/// service answers them: its address.
fn service() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let tokens: Arc<Mutex<HashMap<String, u64>>> = Arc::default();
    std::thread::spawn(move || {
        for (n, sock) in listener.incoming().flatten().enumerate() {
            answer(sock, &tokens, n);
        }
    });
    base
}

fn answer(mut sock: TcpStream, tokens: &Mutex<HashMap<String, u64>>, n: usize) {
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let got = sock.read(&mut buf).unwrap_or(0);
        raw.extend_from_slice(&buf[..got]);
        let text = String::from_utf8_lossy(&raw).to_string();
        match text.find("\r\n\r\n") {
            Some(end) => {
                let len =
                    text.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()));
                if raw.len() >= end + 4 + len.unwrap_or(0) || got == 0 {
                    break;
                }
            }
            None if got == 0 => return,
            None => {}
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let mut first = head.lines().next().unwrap().split(' ');
    let (method, path) = (first.next().unwrap().to_string(), first.next().unwrap().split('?').next().unwrap().to_string());
    let bearer =
        head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("authorization")).map(|(_, v)| v.trim().to_string()));
    let body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let mut t = tokens.lock().unwrap();
    let mut issue = |id: u64| {
        let h = URL_SAFE_NO_PAD.encode(json!({"alg": "HS256"}).to_string());
        let p = URL_SAFE_NO_PAD.encode(json!({"user_id": id, "exp": now() + 3600, "n": n}).to_string());
        let access = format!("{h}.{p}.c2ln");
        t.insert(access.clone(), id);
        json!({"access": access, "refresh": format!("refresh-{id}-{n}")})
    };
    let (status, out) = match (method.as_str(), path.as_str()) {
        ("POST", "/auth/login/") => {
            let who = body["email"].as_str().or(body["username"].as_str()).unwrap_or_default();
            match PEOPLE.iter().find(|(e, p, _)| *e == who && body["password"] == *p) {
                Some((_, _, id)) => (200, issue(*id)),
                None => (400, json!({"non_field_errors": ["Unable to log in with provided credentials."]})),
            }
        }
        ("POST", "/auth/token/refresh/") => {
            let id = body["refresh"].as_str().and_then(|r| r.split('-').nth(1)).and_then(|i| i.parse().ok());
            id.map_or((401, json!({})), |id| (200, issue(id)))
        }
        ("GET", "/auth/user/") => match bearer.and_then(|b| b.strip_prefix("Bearer ").and_then(|tk| t.get(tk).copied())) {
            Some(id) => {
                let (email, _, _) = PEOPLE.iter().find(|(_, _, i)| *i == id).unwrap();
                (200, json!({"pk": id, "username": email, "email": email, "first_name": email.split('@').next().unwrap(), "last_name": ""}))
            }
            None => (401, json!({"detail": "Given token not valid"})),
        },
        _ => (404, json!({})),
    };
    let out = out.to_string();
    let _ = write!(sock, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
}

/// A server with password sign-ins, and the remote MCP server in front of its hub.
struct World {
    _dir: TempDir,
    server: crate::Running,
    mcp: RemoteMcp,
    hub_url: String,
}

fn world(tag: &str) -> World {
    let base = service();
    let dir = TempDir::new(tag);
    let mut cfg = config(dir.path());
    cfg.accounts_password_base = base.clone();
    let server = crate::start_with(&cfg, None).unwrap();
    let endpoint = figcraft_collab_net::Endpoint { host: server.addr().to_string(), path: "/".into(), secure: false, cert: None };
    let mcp = RemoteMcp::new(Settings {
        url: URL.into(),
        password: base,
        hub: Hub { endpoint, limits: cfg.net() },
        data: dir.path().to_path_buf(),
        max_sessions: 8,
        proxy: None,
    });
    World { hub_url: format!("ws://{}/", server.addr()), _dir: dir, server, mcp }
}

fn request(method: &str, path_and_query: &str, headers: &[(&str, &str)], body: &[u8]) -> Request {
    let (path, query) = path_and_query.split_once('?').unwrap_or((path_and_query, ""));
    Request {
        method: method.into(),
        path: path.into(),
        query: crate::dashboard::pairs(query),
        headers: headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())).collect(),
        body: body.to_vec(),
        client: Some("127.0.0.1".parse().unwrap()),
    }
}

fn form(fields: &[(&str, &str)]) -> Vec<u8> {
    fields.iter().map(|(k, v)| format!("{k}={}", figcraft_collab_net::http::encode(v))).collect::<Vec<_>>().join("&").into_bytes()
}

fn header<'a>(r: &'a Response, name: &str) -> Option<&'a str> {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

fn body(r: &Response) -> Value {
    serde_json::from_slice(&r.body).unwrap_or(Value::Null)
}

fn challenge() -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER.as_bytes()))
}

/// Register an assistant: its client id.
fn register(mcp: &RemoteMcp) -> String {
    let r = mcp.handle(&request(
        "POST",
        "/mcp/oauth/register",
        &[("content-type", "application/json")],
        json!({"client_name": "Assistant", "redirect_uris": [REDIRECT], "token_endpoint_auth_method": "none"}).to_string().as_bytes(),
    ));
    assert_eq!(r.status, 201, "{}", String::from_utf8_lossy(&r.body));
    body(&r)["client_id"].as_str().unwrap().to_string()
}

/// Show the sign-in page and send it: the answer.
fn sign_in(mcp: &RemoteMcp, client: &str, email: &str, password: &str) -> Response {
    let page = mcp.handle(&request(
        "GET",
        &format!(
            "/mcp/oauth/authorize?response_type=code&client_id={client}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state=st4te&resource={}",
            figcraft_collab_net::http::encode(REDIRECT),
            challenge(),
            figcraft_collab_net::http::encode(URL)
        ),
        &[],
        b"",
    ));
    assert_eq!(page.status, 200, "{}", String::from_utf8_lossy(&page.body));
    let html = String::from_utf8_lossy(&page.body).to_string();
    let nonce = html.split("name=nonce value=\"").nth(1).and_then(|s| s.split('"').next()).unwrap().to_string();
    mcp.handle(&request(
        "POST",
        "/mcp/oauth/authorize",
        &[("content-type", "application/x-www-form-urlencoded")],
        &form(&[("nonce", &nonce), ("login", email), ("password", password)]),
    ))
}

/// The code in a redirect back to the assistant.
fn code_of(r: &Response) -> String {
    assert_eq!(r.status, 302, "{}", String::from_utf8_lossy(&r.body));
    let to = header(r, "location").unwrap();
    assert!(to.starts_with(REDIRECT) && to.contains("state=st4te"), "{to}");
    to.split("code=").nth(1).unwrap().split('&').next().unwrap().to_string()
}

fn trade(mcp: &RemoteMcp, fields: &[(&str, &str)]) -> Response {
    mcp.handle(&request("POST", "/mcp/oauth/token", &[("content-type", "application/x-www-form-urlencoded")], &form(fields)))
}

/// Everything an assistant does to connect as `email`: its access token.
fn connect(mcp: &RemoteMcp, email: &str, password: &str) -> String {
    let client = register(mcp);
    let code = code_of(&sign_in(mcp, &client, email, password));
    let t = trade(
        mcp,
        &[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", REDIRECT), ("client_id", &client), ("code_verifier", VERIFIER)],
    );
    assert_eq!(t.status, 200, "{}", String::from_utf8_lossy(&t.body));
    body(&t)["access_token"].as_str().unwrap().to_string()
}

/// One MCP message: the answer.
fn rpc(mcp: &RemoteMcp, token: &str, session: Option<&str>, msg: &Value) -> Response {
    let auth = format!("Bearer {token}");
    let mut headers = vec![("authorization", auth.as_str()), ("content-type", "application/json")];
    if let Some(s) = session {
        headers.push(("mcp-session-id", s));
    }
    mcp.handle(&request("POST", "/mcp", &headers, msg.to_string().as_bytes()))
}

/// Initialize a session: its id.
fn initialize(mcp: &RemoteMcp, token: &str) -> String {
    let r = rpc(
        mcp,
        token,
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "clientInfo": {"name": "assistant"}}}),
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    header(&r, "mcp-session-id").unwrap().to_string()
}

/// Call tool `name`: its result.
fn call(mcp: &RemoteMcp, token: &str, session: &str, name: &str, args: Value) -> Value {
    let r = rpc(mcp, token, Some(session), &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": args}}));
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    body(&r)["result"].clone()
}

fn text(result: &Value) -> Value {
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap_or_default()).unwrap_or_else(|_| result["content"][0]["text"].clone())
}

#[test]
fn an_assistant_signs_in_as_a_person_and_designs_live_in_their_file() {
    let w = world("remote-mcp-live");
    // Ada, in the app: an organization, a project and a file in it, open.
    let mut ada = session("Ada");
    ada.execute("account.signInPassword", &json!({"server": w.hub_url, "email": "ada@ext.test", "password": "s3cret"})).unwrap();
    let org = ada.execute("org.create", &json!({"server": w.hub_url, "name": "Aliados"})).unwrap()["org"].as_str().unwrap().to_string();
    let projects = ada.execute("project.create", &json!({"server": w.hub_url, "org": org, "name": "App"})).unwrap();
    let project = projects["projects"][0]["project"].as_str().unwrap().to_string();
    let opened = ada.execute("project.newFile", &json!({"server": w.hub_url, "org": org, "project": project, "name": "Inicio"})).unwrap();
    let file = opened["file"].as_str().unwrap().to_string();
    pump(&mut [&mut ada], "Ada's file", |s| crate::test_util::live(s[0]));

    // Without a token: where to sign in.
    let r = w.mcp.handle(&request("POST", "/mcp", &[("content-type", "application/json")], b"{}"));
    assert_eq!(r.status, 401);
    let challenge = header(&r, "www-authenticate").unwrap();
    assert!(challenge.contains("resource_metadata=\"http://127.0.0.1:9/.well-known/oauth-protected-resource/mcp\""), "{challenge}");
    let prm = body(&w.mcp.handle(&request("GET", "/.well-known/oauth-protected-resource/mcp", &[], b"")));
    assert_eq!(prm["resource"], URL);
    let asm = body(&w.mcp.handle(&request("GET", "/.well-known/oauth-authorization-server", &[], b"")));
    assert_eq!(asm["issuer"], prm["authorization_servers"][0], "the metadata is where the issuer says");
    assert_eq!(asm["code_challenge_methods_supported"], json!(["S256"]));

    // A wrong password gets no code, and isn't echoed.
    let client = register(&w.mcp);
    let wrong = sign_in(&w.mcp, &client, "ada@ext.test", "nope-nope");
    assert_eq!(wrong.status, 401);
    assert!(header(&wrong, "location").is_none() && !String::from_utf8_lossy(&wrong.body).contains("nope-nope"));

    let token = connect(&w.mcp, "ada@ext.test", "s3cret");
    let sid = initialize(&w.mcp, &token);
    let tools = body(&rpc(&w.mcp, &token, Some(&sid), &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"})));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"list_files") && names.contains(&"new_file") && names.contains(&"create_node"), "{names:?}");
    assert!(!names.contains(&"save_file") && !names.contains(&"export"), "nothing that writes on a computer: {names:?}");
    assert_eq!(names.iter().filter(|n| **n == "open_file").count(), 1, "open_file is the remote one");

    let listed = text(&call(&w.mcp, &token, &sid, "list_files", json!({})));
    assert_eq!(listed["organizations"][0]["projects"][0]["files"][0]["file"], file.as_str(), "{listed}");

    let open = call(&w.mcp, &token, &sid, "open_file", json!({"file": file}));
    assert_ne!(open["isError"], true, "{open}");
    assert_eq!(text(&open)["access"], "edit");
    let made = call(
        &w.mcp,
        &token,
        &sid,
        "create_node",
        json!({"type": "rectangle", "name": "Hecho por el asistente", "x": 10, "y": 10, "width": 40, "height": 40}),
    );
    assert_ne!(made["isError"], true, "{made}");

    // Ada sees it in her open file.
    pump(&mut [&mut ada], "the assistant's rectangle", |s| s[0].doc().is_ok_and(|d| d.nodes().any(|n| n.name == "Hecho por el asistente")));
    drop(w.server);
}

#[test]
fn the_assistant_can_only_do_what_the_person_may() {
    let w = world("remote-mcp-access");
    let mut ada = session("Ada");
    ada.execute("account.signInPassword", &json!({"server": w.hub_url, "email": "ada@ext.test", "password": "s3cret"})).unwrap();
    let org = ada.execute("org.create", &json!({"server": w.hub_url, "name": "Aliados"})).unwrap()["org"].as_str().unwrap().to_string();
    let project = ada.execute("project.create", &json!({"server": w.hub_url, "org": org, "name": "App"})).unwrap()["projects"][0]["project"]
        .as_str()
        .unwrap()
        .to_string();
    let file = ada.execute("project.newFile", &json!({"server": w.hub_url, "org": org, "project": project, "name": "Solo ver"})).unwrap()["file"]
        .as_str()
        .unwrap()
        .to_string();
    ada.execute("sharing.add", &json!({"server": w.hub_url, "file": file, "email": "bob@ext.test", "access": "view"})).unwrap();

    let bob = connect(&w.mcp, "bob@ext.test", "b0b-pass");
    let sid = initialize(&w.mcp, &bob);
    let open = text(&call(&w.mcp, &bob, &sid, "open_file", json!({"file": file})));
    assert_eq!(open["access"], "view", "{open}");
    let made = call(&w.mcp, &bob, &sid, "create_node", json!({"type": "rectangle", "x": 0, "y": 0, "width": 10, "height": 10}));
    assert_eq!(made["isError"], true, "a view-only file refuses edits: {made}");

    // A file nobody shared with Bob doesn't open, and he can't put files in Ada's project.
    let other = ada.execute("project.newFile", &json!({"server": w.hub_url, "org": org, "project": project, "name": "Privado"})).unwrap()["file"]
        .as_str()
        .unwrap()
        .to_string();
    ada.execute("project.update", &json!({"server": w.hub_url, "org": org, "project": project, "access": "none"})).unwrap();
    assert_eq!(call(&w.mcp, &bob, &sid, "open_file", json!({"file": other}))["isError"], true);
    assert_eq!(call(&w.mcp, &bob, &sid, "new_file", json!({"org": org, "project": project}))["isError"], true);

    // Ada's assistant can't use Bob's session.
    let ada_token = connect(&w.mcp, "ada@ext.test", "s3cret");
    assert_eq!(rpc(&w.mcp, &ada_token, Some(&sid), &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/list"})).status, 404);
}

#[test]
fn codes_and_refresh_tokens_are_used_once_and_need_the_verifier() {
    let w = world("remote-mcp-tokens");
    let client = register(&w.mcp);
    let code = code_of(&sign_in(&w.mcp, &client, "ada@ext.test", "s3cret"));
    let wrong = trade(&w.mcp, &[("grant_type", "authorization_code"), ("code", &code), ("client_id", &client), ("code_verifier", &"b".repeat(50))]);
    assert_eq!(body(&wrong)["error"], "invalid_grant", "another verifier");

    let code = code_of(&sign_in(&w.mcp, &client, "ada@ext.test", "s3cret"));
    let fields = [("grant_type", "authorization_code"), ("code", code.as_str()), ("client_id", client.as_str()), ("code_verifier", VERIFIER)];
    let first = body(&trade(&w.mcp, &fields));
    assert!(first["access_token"].is_string(), "{first}");
    assert_eq!(body(&trade(&w.mcp, &fields))["error"], "invalid_grant", "a code is used once");

    let refresh = first["refresh_token"].as_str().unwrap();
    let renewed = body(&trade(&w.mcp, &[("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", &client)]));
    assert!(renewed["access_token"].is_string() && renewed["refresh_token"] != first["refresh_token"], "{renewed}");
    assert_eq!(
        body(&trade(&w.mcp, &[("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", &client)]))["error"],
        "invalid_grant",
        "a refresh token is replaced when used"
    );
    let old = rpc(&w.mcp, first["access_token"].as_str().unwrap(), None, &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}));
    assert_eq!(old.status, 401, "the access token of a replaced grant ends with it");

    // The grant outlives a restart: its refresh token still works.
    let refresh = renewed["refresh_token"].as_str().unwrap();
    let again = RemoteMcp::new(Settings {
        url: URL.into(),
        password: String::new(),
        hub: Hub {
            endpoint: figcraft_collab_net::Endpoint { host: w.server.addr().to_string(), path: "/".into(), secure: false, cert: None },
            limits: Default::default(),
        },
        data: w._dir.path().to_path_buf(),
        max_sessions: 1,
        proxy: None,
    });
    assert!(body(&trade(&again, &[("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", &client)]))["access_token"].is_string());
}

#[test]
fn redirect_addresses_are_https_or_this_machine() {
    let w = world("remote-mcp-redirects");
    let reg = |uri: &str| {
        w.mcp
            .handle(&request(
                "POST",
                "/mcp/oauth/register",
                &[("content-type", "application/json")],
                json!({"redirect_uris": [uri]}).to_string().as_bytes(),
            ))
            .status
    };
    assert_eq!(reg("https://claude.ai/api/mcp/auth_callback"), 201);
    assert_eq!(reg("http://127.0.0.1:33418/callback"), 201);
    assert_eq!(reg("http://localhost/cb"), 201);
    assert_eq!(reg("http://evil.example/cb"), 400);
    assert_eq!(reg("https://claude.ai/cb#frag"), 400);
    assert_eq!(reg("https://user@claude.ai/cb"), 400);
    assert_eq!(reg("javascript:alert(1)"), 400);
}

/// A file of an organization's project opened by the assistant follows the organization's design
/// system, as in the person's app: its official library is on and the agent is handed it.
#[test]
fn the_assistant_follows_the_organizations_design_system() {
    let w = world("remote-mcp-standards");
    let mut ada = session("Ada");
    ada.execute("account.signInPassword", &json!({"server": w.hub_url, "email": "ada@ext.test", "password": "s3cret"})).unwrap();
    let org = ada.execute("org.create", &json!({"server": w.hub_url, "name": "Aliados"})).unwrap()["org"].as_str().unwrap().to_string();
    let projects = ada.execute("project.create", &json!({"server": w.hub_url, "org": org, "name": "App"})).unwrap();
    let project = projects["projects"][0]["project"].as_str().unwrap().to_string();
    // The official library: a file of the project with a component, published to the server.
    let kit = ada.execute("project.newFile", &json!({"server": w.hub_url, "org": org, "project": project, "name": "Kit"})).unwrap();
    pump(&mut [&mut ada], "the kit", |s| crate::test_util::live(s[0]));
    let rect = ada.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 80, "height": 32})).unwrap()["id"].clone();
    ada.execute("component.create", &json!({"ids": [rect]})).unwrap();
    pump(&mut [&mut ada], "the component on the server", |s| s[0].live().client().is_some_and(|c| c.pending() == 0));
    ada.execute("library.publishToServer", &json!({})).unwrap();
    let set = ada.execute("org.setDesignSystem", &json!({"server": w.hub_url, "org": org, "library": kit["file"]})).unwrap();
    assert_eq!(set["library"]["name"], "Kit", "{set}");
    let screen = ada.execute("project.newFile", &json!({"server": w.hub_url, "org": org, "project": project, "name": "Inicio"})).unwrap();

    let token = connect(&w.mcp, "ada@ext.test", "s3cret");
    let sid = initialize(&w.mcp, &token);
    let open = call(&w.mcp, &token, &sid, "open_file", json!({"file": screen["file"]}));
    assert_ne!(open["isError"], true, "{open}");
    let standards = text(&call(&w.mcp, &token, &sid, "run_command", json!({"command": "org.standards"})));
    assert_eq!(standards["org"], org.as_str(), "the file is the organization's: {standards}");
    assert_eq!((&standards["library"]["name"], &standards["library"]["enabled"]), (&json!("Kit"), &json!(true)), "{standards}");
    assert!(standards["text"].as_str().is_some_and(|t| t.contains("Kit")), "and the agent is told: {standards}");
    drop(w.server);
}
