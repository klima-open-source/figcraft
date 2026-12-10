//! Signing in from the app, end to end: an identity provider on this machine (its metadata, app
//! registration, a PKCE-checked code and rotating refresh tokens, as an OAuth 2.1 provider does),
//! a browser that comes back to the app with the code, the server checking the tokens. The app
//! signs in, publishes a file that is then its account's, finds it again by account after its
//! access token expired (renewed with the refresh token, which rotates), and signs out.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use figcraft_collab_net::NetLink;
use figcraft_collab_net::http;
use figcraft_engine::Session;
use serde_json::{Value, json};

use crate::accounts_tests::{RESOURCE, token_from, verifier_for};
use crate::test_util::{TempDir, config, live, pump, quick};

/// What the provider remembers.
#[derive(Default)]
pub(crate) struct Idp {
    challenge: String,
    /// The refresh token it takes now (each use rotates it).
    refresh: String,
    rotations: u32,
    revoked: bool,
}

/// Start a provider on a free loopback port: its issuer URL and its memory.
pub(crate) fn provider() -> (String, Arc<Mutex<Idp>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let issuer = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let state = Arc::new(Mutex::new(Idp::default()));
    let (iss, st) = (issuer.clone(), state.clone());
    std::thread::spawn(move || {
        for sock in listener.incoming().flatten() {
            serve(sock, &iss, &st);
        }
    });
    (issuer, state)
}

fn serve(mut sock: TcpStream, issuer: &str, st: &Mutex<Idp>) {
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    // Headers, then the body its Content-Length announces.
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
    let path = head.split(' ').nth(1).unwrap().to_string();
    let form = |k: &str| body.split('&').filter_map(|kv| kv.split_once('=')).find(|(a, _)| *a == k).map(|(_, v)| http::decode(v)).unwrap_or_default();
    let mut s = st.lock().unwrap();
    let (status, answer) = match path.as_str() {
        "/.well-known/oauth-authorization-server" => (
            200,
            json!({"issuer": issuer, "authorization_endpoint": format!("{issuer}/authorize"), "token_endpoint": format!("{issuer}/token"),
                   "registration_endpoint": format!("{issuer}/register"), "revocation_endpoint": format!("{issuer}/revoke")}),
        ),
        "/register" => (201, json!({"client_id": "klima-kraft-test"})),
        "/token" if form("grant_type") == "authorization_code" => {
            let verified = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, form("code_verifier").as_bytes())) == s.challenge;
            if form("code") != "the-code" || !verified || form("client_id") != "klima-kraft-test" || form("resource") != RESOURCE {
                (400, json!({"error": "invalid_grant"}))
            } else {
                s.refresh = "refresh-0".into();
                // An access token that is about to expire: the next use renews it.
                (200, json!({"access_token": token_from(issuer, "ada", json!({})), "refresh_token": s.refresh, "expires_in": 30}))
            }
        }
        "/token" if form("grant_type") == "refresh_token" => {
            if form("refresh_token") != s.refresh || s.refresh.is_empty() {
                (400, json!({"error": "invalid_grant"}))
            } else {
                s.rotations += 1;
                s.refresh = format!("refresh-{}", s.rotations);
                (200, json!({"access_token": token_from(issuer, "ada", json!({})), "refresh_token": s.refresh, "expires_in": 3600}))
            }
        }
        "/revoke" => {
            s.revoked = form("token") == s.refresh;
            s.refresh.clear();
            (200, json!({}))
        }
        _ => (404, json!({})),
    };
    let body = answer.to_string();
    let _ =
        write!(sock, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

/// A browser where the person signs in at once: it goes back to the app with the provider's code.
pub(crate) fn browser(st: Arc<Mutex<Idp>>) -> figcraft_collab_net::oauth::Browser {
    Arc::new(move |url: &str| {
        let query = url.split_once('?').unwrap().1.to_string();
        let get = |k: &str| query.split('&').filter_map(|kv| kv.split_once('=')).find(|(a, _)| *a == k).map(|(_, v)| http::decode(v)).unwrap();
        assert_eq!(get("code_challenge_method"), "S256");
        assert_eq!(get("resource"), RESOURCE);
        st.lock().unwrap().challenge = get("code_challenge");
        let back = format!("{}?code=the-code&state={}", get("redirect_uri"), http::encode(&get("state")));
        std::thread::spawn(move || {
            let page = http::get(&back).unwrap();
            assert_eq!(page.status, 200, "the app thanks the browser");
        });
        Ok(())
    })
}

pub(crate) fn ex(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

#[test]
fn the_app_signs_in_publishes_as_its_account_and_signs_out() {
    let (issuer, idp) = provider();
    let dir = TempDir::new("sign-in");
    let server = crate::start_with(&config(dir.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());

    let mut a = Session::new();
    a.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_guest_config(quick).with_browser(browser(idp.clone()))));
    assert_eq!(ex(&mut a, "account.status", json!({"server": url}))["signedIn"], false);

    let signed = ex(&mut a, "account.signIn", json!({"server": url}));
    assert_eq!(signed["account"]["email"], "ada@example.test");
    assert_eq!(ex(&mut a, "account.status", json!({"server": url}))["signedIn"], true);
    let kept = serde_json::to_string(&a.prefs).unwrap();
    assert!(kept.contains("refresh-0"), "the refresh token is kept with the preferences");
    assert!(!format!("{:?}", a.prefs).contains("refresh-0"), "and never shown in debug output");
    assert!(!ex(&mut a, "account.status", json!({"server": url})).to_string().contains("refresh-0"), "nor in a result");

    // Published signed in, the file is the account's (no owner token is handed out).
    ex(&mut a, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30}));
    ex(&mut a, "collab.publish", json!({"server": url, "name": "Ada's poster"}));
    pump(&mut [&mut a], "the publish", |s| live(s[0]) && s[0].live().published.is_some());
    let published = a.live().published.clone().unwrap();
    assert!(published.owner.is_none(), "an account's file needs no owner token");

    // The access token expired meanwhile: it is renewed (the refresh token rotates) and the file listed.
    let files = ex(&mut a, "account.files", json!({"server": url}));
    assert_eq!(files["files"][0]["file"], published.file.as_str());
    assert_eq!(idp.lock().unwrap().rotations, 1);
    assert!(serde_json::to_string(&a.prefs).unwrap().contains("refresh-1"), "the rotated refresh token replaces the old one");

    // Shared with codes signed in, then stopped: both act as the account (there is no owner token).
    ex(&mut a, "file.new", json!({}));
    ex(&mut a, "pref.publishServer", json!({"url": url}));
    ex(&mut a, "collab.share", json!({}));
    pump(&mut [&mut a], "the share", |s| live(s[0]) && s[0].live().share.as_ref().is_some_and(|sh| sh.links.is_some()));
    let stopped = ex(&mut a, "collab.stop", json!({}));
    assert_eq!(stopped["shared"], false, "stopping sharing an account's file works: {stopped}");
    assert_eq!(ex(&mut a, "account.files", json!({"server": url}))["files"].as_array().unwrap().len(), 2);

    organizations_projects_and_sharing(&mut a, &url, &published.file);

    let out = ex(&mut a, "account.signOut", json!({"server": url}));
    assert_eq!(out["revoked"], true);
    assert!(idp.lock().unwrap().revoked, "the provider was told");
    assert_eq!(ex(&mut a, "account.status", json!({"server": url}))["signedIn"], false);
    assert!(a.execute("account.files", &json!({"server": url})).is_err(), "signed out, the files aren't listed");
}

/// Signed in to `url` and owning `file` there: an organization, a project the file goes into and
/// is opened from, sharing it with a person, everyone and a group, and the organization's activity.
fn organizations_projects_and_sharing(a: &mut Session, url: &str, file: &str) {
    // Organizations, as the account: made, someone invited, listed with your role.
    let made = ex(a, "org.create", json!({"server": url, "name": "Unergy"}));
    assert_eq!(made["role"], "owner");
    let invited = ex(a, "org.invite", json!({"server": url, "org": made["org"], "email": "bob@example.test", "role": "admin"}));
    assert!(invited["people"].as_array().unwrap().iter().any(|p| p["email"] == "bob@example.test" && p["pending"] == true && p["role"] == "admin"));
    assert_eq!(ex(a, "org.list", json!({"server": url}))["orgs"][0]["name"], "Unergy");
    assert!(a.execute("org.invite", &json!({"server": url, "org": made["org"], "email": "x@example.test", "role": "boss"})).is_err());

    // A project of the organization, the published file moved into it and opened from there.
    let made_project = ex(a, "project.create", json!({"server": url, "org": made["org"], "name": "Plantas", "access": "view"}));
    let project = made_project["projects"][0]["project"].clone();
    assert_eq!(made_project["projects"][0]["access"], "view");
    ex(a, "project.moveFile", json!({"server": url, "file": file, "org": made["org"], "project": project}));
    assert_eq!(ex(a, "project.files", json!({"server": url, "org": made["org"], "project": project}))["files"][0]["file"], file);
    let opened = ex(a, "project.open", json!({"server": url, "file": file}));
    assert_eq!(opened["access"], "edit", "the file's owner edits it in the project");
    pump(&mut [a], "the project file", |s| live(s[0]));

    // Shared with someone by email, and with everyone signed in; opened as its owner.
    let shared = ex(a, "sharing.add", json!({"server": url, "file": file, "email": "bob@example.test", "access": "view"}));
    assert_eq!((shared["people"][0]["email"].as_str(), shared["people"][0]["access"].as_str()), (Some("bob@example.test"), Some("view")));
    assert_eq!(ex(a, "sharing.general", json!({"server": url, "file": file, "access": "comment"}))["general"], "comment");
    let info = ex(a, "sharing.info", json!({"server": url, "file": file}));
    assert_eq!((info["yours"].as_str(), info["canShare"].as_bool()), (Some("edit"), Some(true)));
    assert_eq!(ex(a, "sharing.remove", json!({"server": url, "file": file, "email": "bob@example.test"}))["people"], json!([]));
    assert_eq!(ex(a, "sharing.open", json!({"server": url, "file": file}))["access"], "edit");
    assert_eq!(ex(a, "sharing.withMe", json!({"server": url}))["files"], json!([]), "your own files aren't shared with you");

    // A group of the organization the file is shared with, and the record of what was done.
    let groups = ex(a, "group.create", json!({"server": url, "org": made["org"], "name": "Ingeniería"}));
    let group = groups["groups"][0]["group"].clone();
    ex(a, "group.setMembers", json!({"server": url, "org": made["org"], "group": group, "emails": ["bob@example.test"]}));
    let with_group = ex(a, "sharing.addGroup", json!({"server": url, "file": file, "group": group, "access": "view"}));
    assert!(with_group["people"].as_array().unwrap().iter().any(|p| p["group"] == group && p["email"] == "Ingeniería"));
    let activity = ex(a, "org.audit", json!({"server": url, "org": made["org"]}));
    assert!(activity["entries"].as_array().unwrap().iter().any(|e| e["action"] == "shareWithGroup"));
}

/// An organization's design system, end to end: its owner makes a file's team library the
/// official one; a new file follows it when asked (its library on, its own design review left as
/// it is even when the organization keeps review rules), and a file opened from the organization's
/// project follows it as it arrives. The document keeps the library's link without a token:
/// whoever opens it reaches the library with their own account.
#[test]
fn files_of_an_organization_follow_its_design_system() {
    let (issuer, idp) = provider();
    let dir = TempDir::new("org-design-app");
    let server = crate::start_with(&config(dir.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = Session::new();
    a.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_guest_config(quick).with_browser(browser(idp))));
    ex(&mut a, "account.signIn", json!({"server": url}));

    // The kit: a component, published with its library.
    let f = ex(&mut a, "frame.create", json!({"x": 0, "y": 0, "width": 100, "height": 40, "name": "Button"}));
    ex(&mut a, "component.create", json!({"ids": [f["id"]]}));
    ex(&mut a, "collab.publish", json!({"server": url, "name": "Kit"}));
    pump(&mut [&mut a], "the kit", |s| live(s[0]) && s[0].live().published.is_some());
    let kit = a.live().published.clone().unwrap().file;
    ex(&mut a, "library.publishToServer", json!({}));

    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project =
        ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Marca", "access": "edit"}))["projects"][0]["project"].clone();
    ex(&mut a, "project.moveFile", json!({"server": url, "file": kit, "org": org, "project": project}));
    let set = ex(&mut a, "org.setDesignSystem", json!({"server": url, "org": org, "library": kit, "review": {"preset": "strict", "grid": 8}}));
    assert_eq!(
        (set["library"]["name"].as_str(), set["review"]["preset"].as_str(), set["editable"].as_bool()),
        (Some("Kit"), Some("strict"), Some(true))
    );

    // A new file follows it when asked: the library on, the file's own review untouched; asking
    // again changes nothing.
    ex(&mut a, "file.new", json!({}));
    let applied = ex(&mut a, "org.applyDesignSystem", json!({"server": url, "org": org}));
    assert_eq!(applied["library"]["added"].as_bool(), Some(true), "{applied}");
    let doc = a.doc().unwrap();
    assert!(doc.design_review.is_default(), "the organization's review rules aren't applied to files");
    let path = doc.libraries.enabled[0].path.clone();
    assert!(path.contains("org=") && !path.contains("token="), "the document keeps no token: {path}");
    let lib = doc.libraries.enabled[0].id.clone();
    assert!(ex(&mut a, "library.place", json!({"library": lib, "component": "Button", "x": 0, "y": 0}))["id"].is_u64());
    let again = ex(&mut a, "org.applyDesignSystem", json!({"server": url, "org": org}));
    assert_eq!(again["library"]["added"].as_bool(), Some(false), "{again}");

    // A file of the project opened from there follows it as it arrives.
    ex(&mut a, "file.new", json!({}));
    ex(&mut a, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30}));
    ex(&mut a, "collab.publish", json!({"server": url, "name": "Pantalla"}));
    pump(&mut [&mut a], "the screen", |s| live(s[0]) && s[0].live().published.as_ref().is_some_and(|p| p.file != kit));
    let screen = a.live().published.clone().unwrap().file;
    ex(&mut a, "project.moveFile", json!({"server": url, "file": screen, "org": org, "project": project}));
    ex(&mut a, "file.close", json!({"force": true}));
    ex(&mut a, "project.open", json!({"server": url, "file": screen, "org": org}));
    pump(&mut [&mut a], "the screen opened from the project", |s| s[0].doc().is_ok_and(|d| d.name == "Pantalla" && !d.libraries.enabled.is_empty()));
    assert!(a.doc().unwrap().design_review.is_default(), "the file keeps its own design review");
}

/// An organization's skills, end to end: its owner uploads a `.skill` package with a reference
/// and component mappings; in a file opened from the organization's project the agent gets it as
/// a skill, reads its reference, and using it links the file's component to its code. A file
/// from nowhere has no such skills.
#[test]
fn a_file_of_an_organization_offers_its_skills() {
    use std::io::Write as _;
    let (issuer, idp) = provider();
    let dir = TempDir::new("org-skills-app");
    let server = crate::start_with(&config(dir.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = Session::new();
    a.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_guest_config(quick).with_browser(browser(idp))));
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "App", "access": "edit"}))["projects"][0]["project"].clone();
    let mappings = json!({"version": 1, "links": [{"component": "Button", "language": "vue", "name": "UiButton", "importPath": "@/components/ui", "template": "<UiButton />"}]});
    let package = dir.path().join("web.skill");
    {
        let mut z = zip::ZipWriter::new(std::fs::File::create(&package).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (name, text) in [
            ("web/SKILL.md", "---\nname: Web\ndescription: Implement a design in the Nuxt app.\n---\nPut pages under `pages/`.\n".to_string()),
            ("web/references/tokens.md", "Colours come from `tokens.css`.".to_string()),
            ("web/figcraft.connect.json", mappings.to_string()),
        ] {
            z.start_file(name, opts).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    let uploaded = ex(&mut a, "org.uploadSkill", json!({"server": url, "org": org, "path": package.to_string_lossy()}));
    assert_eq!(uploaded["skills"][0]["mappings"], true, "{uploaded}");

    // A file of the project with a Button, opened from there.
    let f = ex(&mut a, "frame.create", json!({"x": 0, "y": 0, "width": 100, "height": 40, "name": "Button"}));
    ex(&mut a, "component.create", json!({"ids": [f["id"]]}));
    ex(&mut a, "collab.publish", json!({"server": url, "name": "Pantalla"}));
    pump(&mut [&mut a], "the screen", |s| live(s[0]) && s[0].live().published.is_some());
    let screen = a.live().published.clone().unwrap().file;
    ex(&mut a, "project.moveFile", json!({"server": url, "file": screen, "org": org, "project": project}));
    ex(&mut a, "file.close", json!({"force": true}));
    ex(&mut a, "project.open", json!({"server": url, "file": screen, "org": org}));
    pump(&mut [&mut a], "the screen opened from the project", |s| s[0].doc().is_ok_and(|d| d.name == "Pantalla") && s[0].doc_org().is_some());

    let book = ex(&mut a, "org.skillBook", json!({}));
    assert_eq!(book["skills"][0]["name"], "Web");
    let body = book["skills"][0]["body"].as_str().unwrap();
    assert!(body.contains("Put pages under `pages/`.") && body.contains("references/tokens.md"), "{body}");
    assert_eq!(ex(&mut a, "org.skillFile", json!({"skill": "web", "path": "references/tokens.md"}))["text"], "Colours come from `tokens.css`.");
    let used = ex(&mut a, "org.useSkill", json!({"skill": "web"}));
    assert_eq!(used["linked"], 1, "{used}");

    // A file opened from nowhere: no organization, no skills.
    ex(&mut a, "file.new", json!({}));
    assert!(a.execute("org.skillBook", &json!({})).is_err());
}

/// Skills kept as folders, as Claude Code keeps them, imported into an organization: the chosen
/// one first, then the whole folder, where the one already there is replaced, a new one uploaded
/// with its reference, and one without a header refused with why.
#[test]
fn claude_code_skill_folders_import_into_an_organization() {
    let (issuer, idp) = provider();
    let dir = TempDir::new("org-skills-folders");
    let server = crate::start_with(&config(dir.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = Session::new();
    a.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_guest_config(quick).with_browser(browser(idp))));
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let skills = dir.path().join("claude-skills");
    for (rel, text) in [
        ("web/SKILL.md", "---\nname: Web\ndescription: Implement a design in the Nuxt app.\n---\nRead references/tokens.md.\n"),
        ("web/references/tokens.md", "Colours come from `tokens.css`."),
        ("copy/SKILL.md", "---\nname: Copy\ndescription: How we write.\n---\nShort sentences.\n"),
        ("broken/SKILL.md", "no header"),
    ] {
        let p = skills.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let found = ex(&mut a, "org.scanSkills", json!({"path": skills.to_string_lossy()}));
    assert_eq!(found["skills"].as_array().unwrap().len(), 3, "{found}");

    let first = ex(&mut a, "org.importSkills", json!({"server": url, "org": org, "path": skills.to_string_lossy(), "skills": ["web"]}));
    assert_eq!(first["results"][0]["status"], "uploaded", "{first}");
    let all = ex(&mut a, "org.importSkills", json!({"server": url, "org": org, "path": skills.to_string_lossy()}));
    let status = |name: &str| all["results"].as_array().unwrap().iter().find(|r| r["name"] == name).map(|r| r["status"].clone());
    assert_eq!(status("Web"), Some(json!("replaced")), "{all}");
    assert_eq!(status("Copy"), Some(json!("uploaded")));
    assert_eq!(status("broken"), Some(json!("failed")));
    let names: Vec<&str> = all["skills"].as_array().unwrap().iter().filter_map(|k| k["name"].as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    let web = ex(&mut a, "org.skill", json!({"server": url, "org": org, "skill": "web"}));
    assert_eq!(web["files"][0]["path"], "references/tokens.md", "the reference travelled with it");
}

/// An organization's design system from a Kligma file, end to end: its owner uploads the file
/// into a project (its components published as its library, and it the official one), links the
/// documentation and writes the guidelines; a new file of the project follows it, and agents read
/// all of it (`org.standards`) but not the organization's review rules, which aren't theirs to
/// follow (nor a finding) any more.
#[test]
fn a_kligma_file_becomes_the_organizations_standards() {
    let (issuer, idp) = provider();
    let dir = TempDir::new("org-standards-app");
    let server = crate::start_with(&config(dir.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = Session::new();
    a.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_guest_config(quick).with_browser(browser(idp))));
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project =
        ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Sistema", "access": "edit"}))["projects"][0]["project"].clone();

    // A file with nothing to publish goes into the project but isn't made official.
    let blank = dir.path().join("blank.figcraft");
    let mut empty = figcraft_doc::Document::new("Blank");
    empty.repair();
    std::fs::write(&blank, figcraft_format::save_bytes(&empty, None).unwrap()).unwrap();
    let up = ex(&mut a, "org.uploadDesignSystem", json!({"server": url, "org": org, "project": project, "path": blank.to_string_lossy()}));
    assert_eq!(up["official"], false, "{up}");

    // A kit with a Button component becomes the official library.
    let f = ex(&mut a, "frame.create", json!({"x": 0, "y": 0, "width": 100, "height": 40, "name": "Button"}));
    ex(&mut a, "component.create", json!({"ids": [f["id"]]}));
    let kit = dir.path().join("kit.figcraft");
    std::fs::write(&kit, figcraft_format::save_bytes(a.doc().unwrap(), None).unwrap()).unwrap();
    let up = ex(&mut a, "org.uploadDesignSystem", json!({"server": url, "org": org, "project": project, "path": kit.to_string_lossy()}));
    assert_eq!(up["official"], true, "{up}");
    assert!(up["library"]["components"].as_u64() >= Some(1), "{up}");
    assert!(
        a.execute("org.setDesignSystem", &json!({"server": url, "org": org, "docsUrl": "http://plain.example.test"})).is_err(),
        "documentation is https"
    );
    let review = json!({"preset": "recommended", "brand": ["#8B5CF6"], "radii": [8]});
    let set = json!({"server": url, "org": org, "docsUrl": "https://design.example.test/kit", "docsLabel": "Kit", "guidelines": "Buttons say what they do.", "review": review});
    ex(&mut a, "org.setDesignSystem", set);

    // A new file of the project follows it, and agents read all of it.
    ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Pantalla"}));
    pump(&mut [&mut a], "the new file following the design system", |s| {
        s[0].doc().is_ok_and(|d| d.name == "Pantalla" && !d.libraries.enabled.is_empty())
    });
    let st = ex(&mut a, "org.standards", json!({}));
    assert_eq!(st["docs"]["url"], "https://design.example.test/kit", "{st}");
    assert_eq!(st["library"]["enabled"], true, "{st}");
    assert!(st["library"]["components"].as_array().is_some_and(|c| c.iter().any(|x| x["name"] == "Button")), "{st}");
    let text = st["text"].as_str().unwrap();
    assert!(text.contains("Buttons say what they do.") && !text.contains("#8B5CF6"), "{text}");
    assert!(st.get("review").is_none(), "{st}");

    // A raw red isn't an organization finding: the brand colours are no rule of its any more.
    let red = ex(&mut a, "node.create", json!({"type": "rectangle", "x": 0, "y": 0, "width": 40, "height": 40, "props": {"fill": "#FF0000"}}));
    let found = ex(&mut a, "org.check", json!({"ids": [red["id"]]}));
    assert!(found["findings"].as_array().is_some_and(Vec::is_empty), "{found}");

    // A file of no organization: no standards.
    ex(&mut a, "file.new", json!({}));
    assert!(ex(&mut a, "org.standards", json!({}))["org"].is_null());
}
