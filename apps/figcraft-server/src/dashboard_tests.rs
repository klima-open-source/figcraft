//! The server's administrators against a real server: they make organizations for their owners,
//! nobody else may (and nobody else makes one at all), and the dashboard does it for them behind a
//! sign-in and a form token.

use figcraft_collab::message::{Admin, AdminReply, Role};
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::dashboard::{COOKIE, Dashboard, Request, Settings};
use crate::test_util::{TempDir, config};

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
