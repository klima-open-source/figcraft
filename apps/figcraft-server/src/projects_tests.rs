//! Projects against a real server: an organization's members see its projects and open their files
//! with the access their role gives (owners and admins edit, members what the project says, guests
//! and outsiders nothing); only a file's owner or the organization's admins move it; and a file
//! taken out of its project disconnects whoever opened it from there.

use figcraft_collab::message::{Access, Admin, AdminReply, Role};
use figcraft_engine::live::Status;
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::test_util::{Raw, TempDir, config, pump, session, snapshot};

fn person(addr: std::net::SocketAddr, who: &str) -> Raw {
    signed_in(addr, &token(who, json!({})))
}

fn refused(reply: AdminReply) -> bool {
    matches!(reply, AdminReply::Failed { .. })
}

fn publish(raw: &mut Raw, name: &str) -> String {
    match ask(raw, Admin::Publish { name: name.into(), snapshot: snapshot(name) }) {
        AdminReply::Published { file, .. } => file.id,
        other => panic!("{other:?}"),
    }
}

/// Ada's organization with Bob (member), Carol (admin) and Gus (guest), and a project whose
/// members may only view; everyone signed in once so their invitations are theirs.
struct World {
    addr: std::net::SocketAddr,
    ada: Raw,
    bob: Raw,
    carol: Raw,
    gus: Raw,
    org: String,
    project: String,
}

fn world(server: &crate::Running) -> World {
    let addr = server.addr();
    let mut ada = person(addr, "ada");
    let org = match ask(&mut ada, Admin::CreateOrg { name: "Unergy".into() }) {
        AdminReply::Org(d) => d.info.id,
        other => panic!("{other:?}"),
    };
    for (who, role) in [("bob", Role::Member), ("carol", Role::Admin), ("gus", Role::Guest)] {
        assert!(!refused(ask(&mut ada, Admin::Invite { org: org.clone(), email: format!("{who}@example.test"), role })));
    }
    let project = match ask(&mut ada, Admin::CreateProject { org: org.clone(), name: "Plantas".into(), access: Some(Access::View) }) {
        AdminReply::Projects(p) => p[0].id.clone(),
        other => panic!("{other:?}"),
    };
    let (mut bob, mut carol, mut gus) = (person(addr, "bob"), person(addr, "carol"), person(addr, "gus"));
    for raw in [&mut bob, &mut carol, &mut gus] {
        ask(raw, Admin::Orgs);
    }
    World { addr, ada, bob, carol, gus, org, project }
}

fn open_access(raw: &mut Raw, file: &str) -> Option<Access> {
    match ask(raw, Admin::OpenProjectFile { file: file.into() }) {
        AdminReply::Link(l) => Some(l.link.access),
        _ => None,
    }
}

#[test]
fn roles_decide_what_a_projects_files_let_people_do() {
    let dir = TempDir::new("projects-roles");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let mut w = world(&server);
    let file = publish(&mut w.ada, "Planos");
    assert!(refused(ask(&mut w.bob, Admin::MoveFile { file: file.clone(), org: w.org.clone(), project: w.project.clone() })), "not Bob's file");
    assert_eq!(ask(&mut w.ada, Admin::MoveFile { file: file.clone(), org: w.org.clone(), project: w.project.clone() }), AdminReply::Done);

    match ask(&mut w.bob, Admin::Projects { org: w.org.clone() }) {
        AdminReply::Projects(p) => assert_eq!((p.len(), p[0].yours, p[0].files), (1, Some(Access::View), 1)),
        other => panic!("{other:?}"),
    }
    assert!(matches!(ask(&mut w.bob, Admin::ProjectFiles { org: w.org.clone(), project: w.project.clone() }), AdminReply::Files(f) if f.len() == 1));
    assert_eq!(open_access(&mut w.bob, &file), Some(Access::View), "a member gets the project's access");
    assert_eq!(open_access(&mut w.carol, &file), Some(Access::Edit), "an admin edits");
    assert_eq!(open_access(&mut w.ada, &file), Some(Access::Edit), "the owner edits");
    assert_eq!(open_access(&mut w.gus, &file), None, "a guest gets nothing from a project");
    assert!(matches!(ask(&mut w.gus, Admin::Projects { org: w.org.clone() }), AdminReply::Projects(p) if p.is_empty()));
    let mut eve = person(w.addr, "eve");
    assert_eq!(open_access(&mut eve, &file), None, "nor does someone outside the organization");

    // Members' access changes: they get the new one; a member can't change the project.
    assert!(refused(ask(
        &mut w.bob,
        Admin::UpdateProject { org: w.org.clone(), project: w.project.clone(), name: None, access: Some(Some(Access::Edit)) }
    )));
    assert!(!refused(ask(
        &mut w.carol,
        Admin::UpdateProject { org: w.org.clone(), project: w.project.clone(), name: None, access: Some(Some(Access::Edit)) }
    )));
    assert_eq!(open_access(&mut w.bob, &file), Some(Access::Edit));
}

#[test]
fn a_file_taken_out_of_its_project_disconnects_whoever_opened_it_there() {
    let dir = TempDir::new("projects-out");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let mut w = world(&server);
    let file = publish(&mut w.ada, "Planos");
    ask(&mut w.ada, Admin::MoveFile { file: file.clone(), org: w.org.clone(), project: w.project.clone() });
    let token = match ask(&mut w.bob, Admin::OpenProjectFile { file: file.clone() }) {
        AdminReply::Link(l) => l.token,
        other => panic!("{other:?}"),
    };
    let mut bob = session("Bob");
    bob.execute("collab.join", &json!({"link": format!("figcraft://join?server=ws://{}/&file={file}&token={token}", w.addr)})).unwrap();
    pump(&mut [&mut bob], "Bob in the file", |s| s[0].live().status == Status::Live && s[0].live().syncing());
    assert_eq!(bob.live().info.as_ref().map(|i| i.access), Some(Access::View));

    // Carol, an admin, takes it out: Bob's way in is gone.
    assert_eq!(ask(&mut w.carol, Admin::MoveFile { file: file.clone(), org: String::new(), project: String::new() }), AdminReply::Done);
    pump(&mut [&mut bob], "Bob disconnected", |s| s[0].live().status != Status::Live);
    assert_eq!(open_access(&mut w.bob, &file), None);
    // The file is still Ada's.
    assert!(matches!(ask(&mut w.ada, Admin::Mine), AdminReply::Mine(f) if f.iter().any(|f| f.id == file)));
}
