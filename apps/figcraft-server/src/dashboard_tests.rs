//! The server's administrators against a real server: they make organizations for their owners,
//! nobody else may (and nobody else makes one at all), and the dashboard does it for them behind a
//! sign-in and a form token.

use figcraft_collab::message::{Access, Admin, AdminReply, OrgDocs, Role};
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::dashboard::{COOKIE, Dashboard, Request, Settings};
use crate::test_util::{TempDir, config, snapshot};

fn start(dir: &TempDir) -> crate::Running {
    let cfg = crate::config::Config { superadmins: "Root@Example.test, other@example.test".into(), ..config(dir.path()) };
    crate::start_with_mail(&cfg, Some(verifier()), None).unwrap()
}

fn all(reply: AdminReply) -> Vec<figcraft_collab::message::OrgSummary> {
    match reply {
        AdminReply::AllOrgs(list) => list,
        other => panic!("{other:?}"),
    }
}

#[test]
fn administrators_make_organizations_for_their_owners() {
    let dir = TempDir::new("superadmin");
    let server = start(&dir);
    let mut root = signed_in(server.addr(), &token("root", json!({})));

    let list = all(ask(&mut root, Admin::CreateOrgFor { name: "Klima".into(), owner: "Ada@Example.test".into() }));
    let org = list.iter().find(|o| o.name == "Klima").unwrap().clone();
    assert_eq!(org.pending_owners, ["ada@example.test"], "an owner waiting to sign in");

    // Ada signs in: the organization is hers, as its owner.
    let mut ada = signed_in(server.addr(), &token("ada", json!({})));
    match ask(&mut ada, Admin::Orgs) {
        AdminReply::Orgs(orgs) => assert!(orgs.iter().any(|o| o.id == org.id && o.role == Role::Owner), "{orgs:?}"),
        other => panic!("{other:?}"),
    }
    let list = all(ask(&mut root, Admin::AllOrgs));
    assert!(list.iter().find(|o| o.id == org.id).unwrap().pending_owners.is_empty(), "taken up");

    // Another owner, then the organization goes, though the administrator isn't in it.
    let list = all(ask(&mut root, Admin::SetOrgOwner { org: org.id.clone(), email: "bob@example.test".into() }));
    assert!(list.iter().find(|o| o.id == org.id).unwrap().owners.contains(&"bob@example.test".to_string()));
    assert!(matches!(ask(&mut root, Admin::DeleteOrg { org: org.id.clone() }), AdminReply::Done));
    assert!(all(ask(&mut root, Admin::AllOrgs)).is_empty());
}

#[test]
fn only_administrators_make_organizations_once_there_are_some() {
    let dir = TempDir::new("superadmin-refused");
    let server = start(&dir);
    let mut ada = signed_in(server.addr(), &token("ada", json!({})));
    for req in [
        Admin::AllOrgs,
        Admin::CreateOrgFor { name: "Mine".into(), owner: "ada@example.test".into() },
        Admin::SetOrgOwner { org: "x".into(), email: "ada@example.test".into() },
        Admin::CreateOrg { name: "Mine".into() },
    ] {
        assert!(matches!(ask(&mut ada, req.clone()), AdminReply::Failed { .. }), "{req:?}");
    }
    let mut root = signed_in(server.addr(), &token("root", json!({})));
    assert!(matches!(ask(&mut root, Admin::CreateOrg { name: "Ours".into() }), AdminReply::Org(_)), "an administrator still may");
    // The app asks first, so it offers what the server allows.
    let may = |raw: &mut _| match ask(raw, Admin::OrgPolicy) {
        AdminReply::OrgPolicy { create, .. } => create,
        other => panic!("{other:?}"),
    };
    assert!(!may(&mut ada) && may(&mut root), "the app tells ada the administrators make them");
    let dir = TempDir::new("superadmin-none");
    let open = crate::start_with_mail(&config(dir.path()), Some(verifier()), None).unwrap();
    let mut bob = signed_in(open.addr(), &token("bob", json!({})));
    assert!(may(&mut bob), "with no administrators, anyone may");
}

fn dashboard(server: &crate::Running, dir: &TempDir) -> Dashboard {
    let hub = figcraft_collab_net::Endpoint { host: server.addr().to_string(), path: "/".into(), secure: false, cert: None };
    Dashboard::new(Settings {
        url: "http://127.0.0.1/admin/".into(),
        issuer: "https://auth.example.test".into(),
        resource: "https://kligma.example.test/".into(),
        password: None,
        hub,
        limits: figcraft_collab_net::NetLimits::default(),
        data: dir.path().to_path_buf(),
    })
}

fn get(sid: Option<&str>) -> Request {
    Request {
        method: "GET".into(),
        path: "/admin/".into(),
        cookies: sid.map(|s| vec![(COOKIE.to_string(), s.to_string())]).unwrap_or_default(),
        ..Request::default()
    }
}

fn post(sid: &str, path: &str, form: &[(&str, &str)]) -> Request {
    Request {
        method: "POST".into(),
        path: path.into(),
        cookies: vec![(COOKIE.to_string(), sid.to_string())],
        form: form.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ..Request::default()
    }
}

/// The form token in a page.
fn csrf(page: &str) -> String {
    let at = page.find("name=csrf value=\"").unwrap() + "name=csrf value=\"".len();
    page[at..].split('"').next().unwrap().to_string()
}

#[test]
fn the_dashboard_makes_organizations_behind_a_sign_in_and_a_form_token() {
    let dir = TempDir::new("dashboard");
    let server = start(&dir);
    let dash = dashboard(&server, &dir);

    let page = dash.handle(&get(None));
    assert!(page.body.contains("/admin/login") && !page.body.contains("name=csrf"), "signed out: a sign-in, no forms");
    assert!(dash.sign_in_with_token(&token("ada", json!({})), 3600).is_err(), "not an administrator");

    let sid = dash.sign_in_with_token(&token("root", json!({})), 3600).unwrap();
    let page = dash.handle(&get(Some(&sid))).body;
    let form = csrf(&page);
    let create = |csrf: &str| post(&sid, "/admin/orgs", &[("csrf", csrf), ("name", "Klima <b>"), ("owner", "ada@example.test")]);

    // Without the form's token, or from another site, nothing is made.
    assert_eq!(dash.handle(&create("wrong")).status, 403);
    let mut elsewhere = create(&form);
    elsewhere.origin = Some("https://evil.example".into());
    assert_eq!(dash.handle(&elsewhere).status, 403);
    assert!(!dash.handle(&get(Some(&sid))).body.contains("Klima &lt;b&gt;"));

    assert_eq!(dash.handle(&create(&form)).status, 303);
    let page = dash.handle(&get(Some(&sid))).body;
    assert!(page.contains("Klima &lt;b&gt;") && !page.contains("Klima <b>"), "listed, its name escaped");
    assert!(page.contains("ada@example.test") && page.contains("role=status"), "its owner, and what was done");

    assert_eq!(dash.handle(&post(&sid, "/admin/logout", &[("csrf", &form)])).status, 303);
    assert!(dash.handle(&get(Some(&sid))).body.contains("/admin/login"), "signed out");
}

fn b64(s: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(s)
}

/// An organization with a bit of everything, made by `root` for Ada, with hostile names: its id
/// and its skill's.
fn seeded(server: &crate::Running) -> (String, String) {
    let mut root = signed_in(server.addr(), &token("root", json!({})));
    let list = all(ask(&mut root, Admin::CreateOrgFor { name: "Aliados <b>".into(), owner: "ada@example.test".into() }));
    let org = list[0].id.clone();
    let mut ada = signed_in(server.addr(), &token("ada", json!({})));
    ask(&mut ada, Admin::Orgs);
    assert!(matches!(ask(&mut ada, Admin::Invite { org: org.clone(), email: "bob@example.test".into(), role: Role::Member }), AdminReply::Org(_)));
    let project = match ask(&mut ada, Admin::CreateProject { org: org.clone(), name: "Plantas <i>".into(), access: Some(Access::View) }) {
        AdminReply::Projects(p) => p[0].id.clone(),
        other => panic!("{other:?}"),
    };
    let file = match ask(&mut ada, Admin::Publish { name: "Inicio <script>".into(), snapshot: snapshot("Inicio") }) {
        AdminReply::Published { file, .. } => file.id,
        other => panic!("{other:?}"),
    };
    assert_eq!(ask(&mut ada, Admin::MoveFile { file, org: org.clone(), project }), AdminReply::Done);
    let skill = b64("---\nname: Web Nuxt\ndescription: Implement in the web app.\n---\nUse <script>alert(1)</script> never.\n");
    let skill = match ask(&mut ada, Admin::UploadSkill { org: org.clone(), file: "SKILL.md".into(), data: skill }) {
        AdminReply::OrgSkills(d) => d.skills[0].id.clone(),
        other => panic!("{other:?}"),
    };
    let docs = OrgDocs { url: "https://design.example.test".into(), label: "Guía".into(), guidelines: "Un botón principal.".into() };
    let set = ask(&mut ada, Admin::SetOrgDesignSystem { org: org.clone(), library: None, review: Default::default(), docs });
    assert!(matches!(set, AdminReply::OrgDesign(_)), "{set:?}");
    (org, skill)
}

#[test]
fn administrators_read_the_whole_server_and_nobody_else_does() {
    let dir = TempDir::new("admin-overview");
    let server = start(&dir);
    let (org, _) = seeded(&server);
    let mut root = signed_in(server.addr(), &token("root", json!({})));
    let overview = match ask(&mut root, Admin::AdminOverview) {
        AdminReply::AdminOverview(o) => o,
        other => panic!("{other:?}"),
    };
    let row = overview.orgs.iter().find(|r| r.summary.id == org).unwrap();
    assert!(row.projects == 1 && row.files == 1 && row.skills == 1 && row.design && row.bytes > 0, "{row:?}");
    assert!(overview.joined >= 1 && overview.invited >= 1, "Ada signed in, Bob is only invited: {overview:?}");
    assert!(overview.activity.iter().any(|a| a.org == org && a.entry.action == "uploadSkill"), "what was done, with its organization");

    let detail = match ask(&mut root, Admin::AdminOrg { org: org.clone() }) {
        AdminReply::AdminOrg(d) => d,
        other => panic!("{other:?}"),
    };
    let bob = detail.members.iter().find(|m| m.member.email == "bob@example.test").unwrap();
    assert!(bob.member.pending && bob.by == "ada@example.test", "invited, by Ada's address: {bob:?}");
    let ada = detail.members.iter().find(|m| m.member.email == "ada@example.test").unwrap();
    assert!(ada.by.contains('@'), "made owner by an administrator, who is in no organization: still an address ({ada:?})");
    assert!(detail.files.len() == 1 && detail.files[0].project == "Plantas <i>" && detail.files[0].owner == "ada@example.test", "{:?}", detail.files);
    assert!(detail.skills[0].instructions.contains("<script>") && detail.design.docs.url.starts_with("https://"));

    match ask(&mut root, Admin::AdminAccounts) {
        AdminReply::AdminAccounts(list) => {
            let bob = list.iter().find(|a| a.email == "bob@example.test").unwrap();
            assert!(!bob.joined && bob.memberships[0].org == org, "{bob:?}");
        }
        other => panic!("{other:?}"),
    }
    let mut ada = signed_in(server.addr(), &token("ada", json!({})));
    for req in [Admin::AdminOverview, Admin::AdminOrg { org }, Admin::AdminAccounts] {
        assert!(matches!(ask(&mut ada, req.clone()), AdminReply::Failed { .. }), "an owner isn't an administrator: {req:?}");
    }
}

fn page(dash: &Dashboard, sid: &str, path: &str) -> String {
    let res = dash.handle(&Request { path: path.into(), ..get(Some(sid)) });
    assert_eq!(res.status, 200, "{path}: {}", res.body);
    res.body
}

#[test]
fn the_dashboard_shows_an_organization_in_full_its_names_escaped() {
    let dir = TempDir::new("admin-pages");
    let server = start(&dir);
    let (org, skill) = seeded(&server);
    let dash = dashboard(&server, &dir);
    let sid = dash.sign_in_with_token(&token("root", json!({})), 3600).unwrap();

    let overview = page(&dash, &sid, "/admin/");
    assert!(overview.contains(&format!("/admin/orgs/{org}")) && overview.contains("Aliados &lt;b&gt;"), "linked, escaped");
    assert!(overview.contains("Actividad reciente") && overview.contains("Subió una habilidad"));

    let detail = page(&dash, &sid, &format!("/admin/orgs/{org}"));
    for id in ["personas", "proyectos", "archivos", "grupos", "sistema", "habilidades", "actividad", "acciones"] {
        assert!(detail.contains(&format!("id={id}")), "section {id}");
    }
    assert!(detail.contains("bob@example.test") && detail.contains("Plantas &lt;i&gt;") && detail.contains("Inicio &lt;script&gt;"));
    assert!(detail.contains("https://design.example.test") && detail.contains("Web Nuxt"));
    assert!(!detail.contains("<script>") && !detail.contains("<b>") && !detail.contains("<i>"), "nothing anyone named is markup");
    assert!(detail.contains("name=csrf"), "its actions carry the form token");

    let skill_page = page(&dash, &sid, &format!("/admin/orgs/{org}/skills/{skill}"));
    assert!(skill_page.contains("&lt;script&gt;alert(1)&lt;/script&gt;") && !skill_page.contains("<script>"), "instructions as text");

    let accounts = page(&dash, &sid, "/admin/accounts");
    assert!(accounts.contains("bob@example.test") && accounts.contains("Solo invitada"));

    let missing = dash.handle(&Request { path: "/admin/orgs/../etc".into(), ..get(Some(&sid)) });
    assert_eq!(missing.status, 404, "only ids make a path");
}
