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

/// Signed in and without the server's key, a file shared online is the account's: links that
/// expire, a drawing with a repeat, renaming it and removing someone all go as the account.
#[test]
fn a_signed_in_account_shares_and_manages_its_file_without_the_key() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("account-share"), TempDir::new("account-share-copies"));
    let server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    ex(&mut a, "pref.publishServer", json!({"url": url}));
    {
        let doc = a.doc_mut().unwrap();
        let page = doc.first_page().unwrap();
        let g = doc.create(page, figcraft_doc::NodeKind::Group, "Petals", 0.0, 0.0, 10.0, 10.0).unwrap();
        doc.node_mut(g).unwrap().repeat = Some(Box::new(figcraft_doc::Repeat { kind: figcraft_doc::RepeatKind::Radial, count: 8, offset: 20.0 }));
    }
    let week = crate::store::now() + 7 * 86_400;
    ex(&mut a, "collab.share", json!({"expires": week}));
    pump(&mut [&mut a], "the share", |s| live(s[0]) && s[0].live().share.as_ref().is_some_and(|sh| sh.links.is_some()));
    let shared = a.live_summary()["share"].clone();
    assert_eq!(shared["expires"], week, "the links others get expire");
    let published = a.live().published.clone().unwrap();
    assert!(published.owner.is_none(), "the account's file: no owner token");
    // Renaming it, as the account (no owner token, nothing recorded for it here).
    ex(&mut a, "collab.manageFile", json!({"file": published.file, "action": "rename", "name": "Flor"}));
    let links = ex(&mut a, "collab.manageFile", json!({"file": published.file, "action": "links"}));
    assert!(links["links"].as_array().is_some_and(|l| l.len() > 1), "{links}");
    // Someone who joined with the code is removed by the account.
    let mut b = crate::test_util::join(shared["editLink"].as_str().unwrap(), "Bea");
    pump(&mut [&mut a, &mut b], "Bea in the file", |s| live(s[1]) && !s[0].live().peers.is_empty());
    assert!(figcraft_engine::live::can_remove_people(&a));
    let client = *a.live().peers.keys().next().unwrap();
    ex(&mut a, "collab.removePerson", json!({"client": client}));
    pump(&mut [&mut a, &mut b], "Bea out", |s| s[0].live().peers.is_empty());
}

#[test]
fn opening_in_the_background_with_a_copy_kept_opens_only_the_live_file() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-once"), TempDir::new("online-first-once-copies"));
    let server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Plantas"}))["projects"][0]["project"].clone();
    let made = ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Plano"}));
    pump(&mut [&mut a], "the new file", |s| live(s[0]));
    ex(&mut a, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30}));
    pump(&mut [&mut a], "the rectangle on the server", |s| confirmed(s[0]));
    assert_eq!(a.keep_offline_copies(), 1);
    ex(&mut a, "collab.leave", json!({}));

    // A later run opens it from Home, as the app does: in the background, the server reachable.
    let mut b = app(&idp, &copies);
    b.prefs = a.prefs.clone();
    let tabs = b.docs.len();
    assert_eq!(b.start_background("project.open", json!({"server": url, "file": made["file"]})).unwrap(), None);
    assert_eq!(b.docs.len(), tabs, "the offline copy doesn't open while the server's answer is on its way");
    pump(&mut [&mut b], "the file from the server", |s| live(s[0]));
    assert_eq!(b.docs.len(), tabs + 1, "one tab more: the live file");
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

#[test]
fn a_file_on_this_computer_goes_online_in_a_project_and_moves_to_another() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-move"), TempDir::new("online-first-move-copies"));
    let _server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", _server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Plantas"}));
    let projects = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Redes"}))["projects"].clone();
    let id_of = |name: &str| projects.as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["project"].clone();
    let (plantas, redes) = (id_of("Plantas"), id_of("Redes"));
    let files_in = |s: &mut Session, project: &Value| ex(s, "project.files", json!({"server": url, "org": org, "project": project}))["files"].clone();

    // A new file on this computer, with unsaved work in it.
    ex(&mut a, "file.new", json!({"name": "Plano"}));
    let rect = ex(&mut a, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30}))["id"].clone();
    let tabs = a.docs.len();
    let moved = ex(&mut a, "project.moveOpenFile", json!({"server": url, "org": org, "project": plantas}));
    assert_eq!(moved["uploaded"], true, "{moved}");
    pump(&mut [&mut a], "the file from the server", |s| live(s[0]));
    assert_eq!(a.docs.len(), tabs, "the file from the server takes the local tab's place");
    assert_eq!(a.ds().unwrap().doc.name, "Plano");
    assert_eq!(x_of(&mut a, &rect), 10.0, "what was unsaved went with it");
    assert_eq!(files_in(&mut a, &plantas)[0]["file"], moved["file"], "it is in the project");
    assert!(a.live().org_file.is_some(), "an organization file now: its offline copy is kept");

    // Moved again, to the other project: the same file, nothing uploaded.
    let again = ex(&mut a, "project.moveOpenFile", json!({"server": url, "org": org, "project": redes}));
    assert_eq!(again["uploaded"], false, "{again}");
    assert_eq!(again["file"], moved["file"]);
    assert!(files_in(&mut a, &plantas).as_array().unwrap().is_empty(), "it left the first project");
    assert_eq!(files_in(&mut a, &redes)[0]["file"], moved["file"]);
}

#[test]
fn a_rename_shows_for_everyone_in_projects_and_in_recents() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-rename"), TempDir::new("online-first-rename-copies"));
    let _server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", _server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Plantas"}))["projects"][0]["project"].clone();
    let made = ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Plano"}));
    pump(&mut [&mut a], "the new file", |s| live(s[0]));

    // Someone else opens it, then leaves: it stays in their recents.
    let mut b = app(&idp, &TempDir::new("online-first-rename-b"));
    b.prefs = a.prefs.clone();
    b.prefs.recent_org_files.clear();
    ex(&mut b, "project.open", json!({"server": url, "file": made["file"], "org": org, "project": project, "name": "Plano"}));
    pump(&mut [&mut a, &mut b], "the file for the second person", |s| live(s[1]));
    let mut c = app(&idp, &TempDir::new("online-first-rename-c"));
    c.prefs = b.prefs.clone();

    // Renamed by the first person: the second one's tab says it, and so do their recents.
    ex(&mut a, "file.rename", json!({"name": "Plano general"}));
    pump(&mut [&mut a, &mut b], "the new name", |s| s[1].ds().is_ok_and(|d| d.doc.name == "Plano general"));
    b.note_org_file_names();
    let recent = ex(&mut b, "project.recent", json!({"server": url}));
    assert_eq!(recent["files"][0]["name"], "Plano general", "{recent}");

    // The project lists it by its new name, and a recents list that wasn't open learns it from there.
    let listed = ex(&mut a, "project.files", json!({"server": url, "org": org, "project": project}));
    assert_eq!(listed["files"][0]["name"], "Plano general", "{listed}");
    assert_eq!(c.prefs.recent_org_files[0].name, "Plano", "not open: still the old name");
    let recent = ex(&mut c, "project.recent", json!({"server": url, "refresh": true}));
    assert_eq!(recent["files"][0]["name"], "Plano general", "{recent}");
}

/// Opened again on a computer that keeps its copy: the copy shows at once and only what changed
/// since comes over (the server's batches on top of the kept replica); a copy from an earlier
/// version, without the server's replica, still opens, with the whole document.
#[test]
fn a_kept_copy_opens_at_once_and_catches_up() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-reopen"), TempDir::new("online-first-reopen-copies"));
    let server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Plantas"}))["projects"][0]["project"].clone();
    let made = ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Plano"}));
    pump(&mut [&mut a], "the new file", |s| live(s[0]));
    let mine = ex(&mut a, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30}))["id"].clone();
    pump(&mut [&mut a], "the rectangle on the server", |s| confirmed(s[0]));
    assert_eq!(a.keep_offline_copies(), 1);
    let prefs = a.prefs.clone();
    ex(&mut a, "collab.leave", json!({}));
    drop(a);

    // Someone else changes the file meanwhile.
    let mut b = app(&idp, &TempDir::new("online-first-reopen-other"));
    b.prefs = prefs.clone();
    ex(&mut b, "project.open", json!({"server": url, "file": made["file"]}));
    pump(&mut [&mut b], "the other run in the file", |s| live(s[0]));
    let theirs = ex(&mut b, "shape.rectangle", json!({"x": 300, "y": 10, "width": 20, "height": 20}))["id"].clone();
    pump(&mut [&mut b], "their rectangle on the server", |s| confirmed(s[0]));
    ex(&mut b, "collab.leave", json!({}));
    // Sign-ins renew as they are used: the next run has the newest one.
    let prefs = b.prefs.clone();

    // This computer opens it again: its copy is in a tab before anything arrives.
    let mut c = app(&idp, &copies);
    c.prefs = prefs.clone();
    let tabs = c.docs.len();
    let opened = ex(&mut c, "project.open", json!({"server": url, "file": made["file"]}));
    assert_eq!(opened["fromCopy"], true, "{opened}");
    assert_eq!(c.docs.len(), tabs + 1, "the copy shows at once");
    assert_eq!(x_of(&mut c, &mine), 10.0, "with what it had");
    pump(&mut [&mut c], "caught up", |s| live(s[0]) && confirmed(s[0]));
    assert_eq!(c.docs.len(), tabs + 1, "in the same tab");
    assert_eq!(x_of(&mut c, &theirs), 300.0, "and what changed since");
    assert_eq!(c.keep_offline_copies(), 1);
    ex(&mut c, "collab.leave", json!({}));
    let prefs = c.prefs.clone();
    drop(c);

    // A copy written before the server's replica was kept: opened with the whole document.
    for entry in std::fs::read_dir(copies.path()).unwrap() {
        let dir = entry.unwrap().path();
        let doc = std::fs::read(dir.join("copy.figcraft")).unwrap();
        std::fs::write(dir.join("confirmed.figcraft"), doc).unwrap();
        std::fs::remove_file(dir.join("confirmed.sync")).unwrap();
    }
    let mut d = app(&idp, &copies);
    d.prefs = prefs;
    let opened = ex(&mut d, "project.open", json!({"server": url, "file": made["file"]}));
    assert_eq!(opened["fromCopy"], true);
    pump(&mut [&mut d], "caught up from an older copy", |s| live(s[0]) && confirmed(s[0]));
    assert_eq!((x_of(&mut d, &mine), x_of(&mut d, &theirs)), (10.0, 300.0));
    assert!(!d.docs.iter().any(|t| t.doc.name.ends_with("(offline copy)")), "nothing opened beside it");
}

/// Opening a project's file that is open already brings its tab to the front: no second tab, from
/// the foreground or in the background as Home opens it.
#[test]
fn opening_a_file_open_already_goes_to_its_tab() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-twice"), TempDir::new("online-first-twice-copies"));
    let server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Sun Talk"}))["projects"][0]["project"].clone();
    let made = ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Sun Talk"}));
    pump(&mut [&mut a], "the file", |s| live(s[0]));
    let (tabs, at) = (a.docs.len(), a.active);
    // Another tab in front, then the file opened again.
    ex(&mut a, "file.new", json!({}));
    let again = ex(&mut a, "project.open", json!({"server": url, "file": made["file"], "org": org, "project": project}));
    assert_eq!(again["alreadyOpen"], true, "{again}");
    assert_eq!((a.docs.len(), a.active), (tabs + 1, at), "no second tab: its tab is in front");
    assert!(live(&a), "still live");
    // From Home, in the background: the same.
    ex(&mut a, "doc.switch", json!({"index": tabs}));
    assert!(a.start_background("project.open", json!({"server": url, "file": made["file"], "org": org})).unwrap().is_some());
    assert_eq!((a.docs.len(), a.active), (tabs + 1, at));
}

/// An organization file's picture: sent while it changes (at once after Set as thumbnail),
/// kept by the server, and given to whoever lists the file, again only when it changed.
#[test]
fn an_organization_files_picture_is_kept_and_shown() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-thumbs"), TempDir::new("online-first-thumbs-copies"));
    let server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Plantas"}))["projects"][0]["project"].clone();
    let made = ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Plano"}));
    let file = made["file"].as_str().unwrap().to_string();
    pump(&mut [&mut a], "the file", |s| live(s[0]));
    let frame =
        ex(&mut a, "node.create", json!({"type": "frame", "x": 0, "y": 0, "width": 200, "height": 120, "props": {"fill": "#3366FF"}}))["id"].clone();
    ex(&mut a, "shape.rectangle", json!({"x": 400, "y": 300, "width": 50, "height": 50}));
    pump(&mut [&mut a], "the frame on the server", |s| confirmed(s[0]));

    // Nothing listed has a picture yet.
    let listed = ex(&mut a, "project.thumbnails", json!({"server": url, "files": [file]}));
    assert_eq!(listed["files"][0]["hash"], "", "{listed}");
    // The app sends one: the file changed.
    let send = a.thumbnail_due(1_000.0).expect("a picture to send");
    assert_eq!(send["file"], file.as_str());
    ex(&mut a, "project.setThumbnail", send);
    assert!(a.thumbnail_due(1_001.0).is_none(), "nothing changed since");
    let listed = ex(&mut a, "project.thumbnails", json!({"server": url, "files": [file]}));
    let hash = listed["files"][0]["hash"].as_str().unwrap().to_string();
    assert!(!hash.is_empty());
    let (_, png) = a.org_thumbnail(&url, &file).expect("its picture");
    assert!(png.starts_with(b"\x89PNG"), "a PNG");
    // Asked again: the same picture, not sent again.
    let again = ex(&mut a, "project.thumbnails", json!({"server": url, "files": [file]}));
    assert_eq!(again["files"][0]["hash"], hash.as_str());

    // A cover (the frame alone, not the whole page): its picture goes at once, without waiting the minute.
    ex(&mut a, "object.setThumbnail", json!({"id": frame}));
    pump(&mut [&mut a], "the cover on the server", |s| confirmed(s[0]));
    let send = a.thumbnail_due(1_002.0).expect("the cover's picture at once");
    ex(&mut a, "project.setThumbnail", send);
    let listed = ex(&mut a, "project.thumbnails", json!({"server": url, "files": [file]}));
    assert_ne!(listed["files"][0]["hash"], hash.as_str(), "a new picture");

    // Not a PNG: refused.
    let bad = a.execute("project.setThumbnail", &json!({"server": url, "file": file, "png": "aGVsbG8="}));
    assert!(bad.is_err_and(|e| e.to_string().contains("PNG")));
}

/// A project's file opened for the first time has its tab at once, standing in for it (read-only,
/// saying it is on its way), and arrives in that tab.
#[test]
fn a_file_opened_has_its_tab_at_once_and_arrives_in_it() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-standin"), TempDir::new("online-first-standin-copies"));
    let server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Plantas"}))["projects"][0]["project"].clone();
    let made = ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Plano"}));
    pump(&mut [&mut a], "the file", |s| live(s[0]));
    ex(&mut a, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30}));
    pump(&mut [&mut a], "on the server", |s| confirmed(s[0]));
    let prefs = a.prefs.clone();
    ex(&mut a, "collab.leave", json!({}));

    // Another computer (no copy kept) opens it.
    let mut b = app(&idp, &TempDir::new("online-first-standin-other"));
    b.prefs = prefs;
    let tabs = b.docs.len();
    ex(&mut b, "project.open", json!({"server": url, "file": made["file"], "name": "Plano"}));
    assert_eq!((b.docs.len(), b.active), (tabs + 1, tabs), "its tab, in front, at once");
    let uid = b.ds().unwrap().uid;
    assert_eq!(b.ds().unwrap().doc.name, "Plano");
    assert_eq!(b.live_read_only(uid), Some(figcraft_engine::live::OPENING), "read-only, on its way");
    assert!(b.live().is_opening(), "its canvas says it is opening");
    pump(&mut [&mut b], "the file", |s| live(s[0]));
    assert!(!b.live().is_opening(), "and stops once it is here");
    assert_eq!(b.docs.len(), tabs + 1, "in that tab");
    assert_eq!(b.ds().unwrap().uid, uid);
    assert_eq!(b.live_read_only(uid), None, "editable now");
    assert!(b.ds().unwrap().doc.nodes().any(|n| matches!(n.kind, figcraft_doc::NodeKind::Rectangle)), "with what the file has");
}

#[test]
fn everyone_in_the_organization_can_be_mentioned_in_its_files() {
    let (issuer, idp) = provider();
    let (data, copies) = (TempDir::new("online-first-mention"), TempDir::new("online-first-mention-copies"));
    let server = crate::start_with(&config(data.path()), Some(verifier_for(&issuer))).unwrap();
    let url = format!("ws://{}/", server.addr());
    let mut a = app(&idp, &copies);
    ex(&mut a, "account.signIn", json!({"server": url}));
    let org = ex(&mut a, "org.create", json!({"server": url, "name": "Unergy"}))["org"].clone();
    ex(&mut a, "org.invite", json!({"server": url, "org": org, "email": "bob@example.test"}));
    ex(&mut a, "org.invite", json!({"server": url, "org": org, "email": "carol@example.test"}));
    // Bob has signed in since and opened Kligma (his organizations listed: the invitation is his);
    // Carol's invitation still waits.
    let mut bob = crate::accounts_tests::signed_in(server.addr(), &crate::accounts_tests::token_from(&issuer, "bob", json!({})));
    crate::accounts_tests::ask(&mut bob, figcraft_collab::message::Admin::Orgs);
    let project = ex(&mut a, "project.create", json!({"server": url, "org": org, "name": "Plantas"}))["projects"][0]["project"].clone();
    ex(&mut a, "project.newFile", json!({"server": url, "org": org, "project": project, "name": "Plano"}));
    pump(&mut [&mut a], "the file", |s| live(s[0]));
    // Bob never wrote in this file: he is offered once the organization's members were asked for.
    assert!(!a.mention_names().iter().any(|n| n == "bob"));
    let people = ex(&mut a, "org.people", json!({"server": url}));
    assert_eq!(people["people"], json!(["ada", "bob"]), "the members who signed in, not an invitation");
    assert!(a.mention_names().iter().any(|n| n == "bob"));
    ex(&mut a, "comment.add", json!({"x": 10, "y": 10, "text": "@bob mira el plano"}));
    let listed = ex(&mut a, "comment.list", json!({}));
    assert_eq!(listed["comments"][0]["mentions"][0]["name"], "bob");
    assert_eq!(listed["comments"][0]["mentions"][0]["known"], true, "a person of the file");
}
