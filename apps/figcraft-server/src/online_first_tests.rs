//! Online first, end to end: a file made in an organization's project lives on the server and opens
//! live; the app keeps an offline copy of it; a later run that can't reach the server opens that
//! copy, not connected, and what is done there reaches the server's file once it is back.

use std::sync::Arc;

use figcraft_collab_net::NetLink;
use figcraft_engine::Session;
use serde_json::{Value, json};

use crate::accounts_tests::verifier_for;
use crate::sign_in_tests::{browser, ex, provider};
use crate::test_util::{TempDir, config, live, pump, quick};

/// An app run signed in through `idp`'s browser, keeping offline copies in `copies`.
fn app(idp: &Arc<std::sync::Mutex<crate::sign_in_tests::Idp>>, copies: &TempDir) -> Session {
    let mut s = Session::new();
    s.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_guest_config(quick).with_browser(browser(idp.clone()))));
    s.live.offline_dir = Some(copies.path().to_path_buf());
    s
}

/// Where layer `id` is across, in the open file.
fn x_of(s: &mut Session, id: &Value) -> f64 {
    s.execute("node.get", &json!({"id": id})).unwrap()["x"].as_f64().unwrap()
}

/// Everything in the open file is confirmed by the server.
fn confirmed(s: &Session) -> bool {
    let (Some(c), Ok(ds)) = (s.live().client(), s.ds()) else { return false };
    c.pending() == 0 && c.confirmed().document().nodes().count() == ds.doc.nodes().count()
}

#[test]
fn an_org_file_lives_on_the_server_and_its_offline_copy_syncs_when_it_is_back() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first"), TempDir::new("online-first-copies"));
    let mut cfg = config(data.path());
    let mut server = crate::start_with(&cfg, Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());

    // Made in the project, on the server, and open live.
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Plantas"}))["projects"][0]["project"].clone();
    let made = ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Plano"}));
    assert_eq!(made["offline"], false);
    pump(&mut [&mut a], "the new file", |s| live(s[0]));
    let listed = ex(&mut a, "project.files", json!({"server": url, "org": org, "project": project}));
    assert_eq!(listed["files"][0]["file"], made["file"], "the new file is in the project: {listed}");
    assert_eq!(a.ds().unwrap().doc.name, "Plano");

    // Something drawn reaches the server; the app keeps a copy of the file.
    let rect = ex(&mut a, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30}))["id"].clone();
    pump(&mut [&mut a], "the rectangle on the server", |s| confirmed(s[0]));
    assert_eq!(a.keep_offline_copies(), 1);
    assert_eq!(a.keep_offline_copies(), 0, "nothing changed since");

    // The server goes away; a later run of the app opens the file from its copy, not connected.
    // This run quits first (as a later run of the app would find it).
    ex(&mut a, "collab.leave", json!({}));
    let addr = server.addr();
    server.stop();
    drop(server);
    let mut b = app(&idp, &copies);
    b.prefs = a.prefs.clone();
    let opened = ex(&mut b, "project.open", json!({"server": url, "file": made["file"]}));
    assert_eq!(opened["offline"], true, "{opened}");
    assert!(b.live().rejoinable(), "the copy can be synced by joining again");
    assert!(b.live().disconnected(), "and says it isn't connected");
    assert_eq!(x_of(&mut b, &rect), 10.0, "the copy has what was drawn");
    ex(&mut b, "node.set", json!({"id": rect, "props": {"x": 200}}));

    // Back on the same address: joining again puts the offline work on top of the server's file.
    cfg.listen = addr.to_string();
    let _server = crate::start_with(&cfg, Some(verifier_for(&issuer))).unwrap();
    ex(&mut b, "collab.reconnect", json!({}));
    pump(&mut [&mut b], "the copy synced", |s| live(s[0]) && confirmed(s[0]));
    assert_eq!(x_of(&mut b, &rect), 200.0);
    assert!(!b.docs.iter().any(|d| d.doc.name.ends_with("(offline copy)")), "nothing had to open beside it");

    // Another run that reaches the server sees it there.
    let mut c = app(&idp, &TempDir::new("online-first-other"));
    c.prefs = b.prefs.clone();
    ex(&mut c, "project.open", json!({"server": url, "file": made["file"]}));
    pump(&mut [&mut c], "the file from the server", |s| live(s[0]));
    assert_eq!(x_of(&mut c, &rect), 200.0, "the offline change is on the server");
}

#[test]
fn without_a_copy_an_unreachable_server_is_an_error() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-none"), TempDir::new("online-first-none-copies"));
    let mut server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    server.stop();
    drop(server);
    assert!(a.execute("project.open", &json!({"server": url, "file": "never-opened"})).is_err(), "no copy: nothing to open");
}
