//! Step 5 of accounts against a real server: giving a file to someone else, sharing it with a group
//! of the organization (whose members come and go, taking the access with them at once), and the
//! record of what was done that the organization's owners and admins read.

use figcraft_collab::message::{Access, Admin, AdminReply, Role};
use figcraft_engine::Session;
use figcraft_engine::live::Status;
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::test_util::{Raw, TempDir, config, pump, session, snapshot};

fn person(addr: std::net::SocketAddr, who: &str) -> Raw {
    signed_in(addr, &token(who, json!({})))
}

fn publish(raw: &mut Raw, name: &str) -> String {
    match ask(raw, Admin::Publish { name: name.into(), snapshot: snapshot(name) }) {
        AdminReply::Published { file, .. } => file.id,
        other => panic!("{other:?}"),
    }
}

fn open(raw: &mut Raw, file: &str) -> Option<(Access, String)> {
    match ask(raw, Admin::OpenFile { file: file.into() }) {
        AdminReply::Link(l) => Some((l.link.access, l.token)),
        _ => None,
    }
}

fn refused(r: AdminReply) -> bool {
    matches!(r, AdminReply::Failed { .. })
}

fn mine(raw: &mut Raw) -> Vec<String> {
    match ask(raw, Admin::Mine) {
        AdminReply::Mine(f) => f.into_iter().map(|f| f.id).collect(),
        other => panic!("{other:?}"),
    }
}

fn join(addr: std::net::SocketAddr, file: &str, token: &str) -> Session {
    let mut s = session("Someone");
    s.execute("collab.join", &json!({"link": format!("figcraft://join?server=ws://{addr}/&file={file}&token={token}")})).unwrap();
    pump(&mut [&mut s], "in the file", |s| s[0].live().status == Status::Live && s[0].live().syncing());
    s
}

/// Ada's organization with Bob and Carol as members, everyone signed in once.
fn org(addr: std::net::SocketAddr) -> (Raw, Raw, Raw, String) {
    let mut ada = person(addr, "ada");
    let org = match ask(&mut ada, Admin::CreateOrg { name: "Unergy".into() }) {
        AdminReply::Org(d) => d.info.id,
        other => panic!("{other:?}"),
    };
    for who in ["bob", "carol"] {
        ask(&mut ada, Admin::Invite { org: org.clone(), email: format!("{who}@example.test"), role: Role::Member });
    }
    let (mut bob, mut carol) = (person(addr, "bob"), person(addr, "carol"));
    ask(&mut bob, Admin::Orgs);
    ask(&mut carol, Admin::Orgs);
    (ada, bob, carol, org)
}

#[test]
fn a_file_goes_to_someone_known_and_its_old_owner_keeps_editing() {
    let dir = TempDir::new("teams-transfer");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();
    let mut ada = person(addr, "ada");
    let file = publish(&mut ada, "Planos");
    assert!(refused(ask(&mut ada, Admin::TransferFile { file: file.clone(), email: "bob@example.test".into() })), "Bob never signed in here");
    let (_, mut bob, _, _) = org(addr);
    assert!(refused(ask(&mut bob, Admin::TransferFile { file: file.clone(), email: "bob@example.test".into() })), "only its owner gives it away");
    assert_eq!(ask(&mut ada, Admin::TransferFile { file: file.clone(), email: "Bob@example.test".into() }), AdminReply::Done);
    assert_eq!(mine(&mut bob), vec![file.clone()]);
    assert!(!mine(&mut ada).contains(&file));
    assert_eq!(open(&mut ada, &file).map(|o| o.0), Some(Access::Edit), "the old owner keeps editing");
    assert!(refused(ask(&mut ada, Admin::TransferFile { file, email: "carol@example.test".into() })), "and no longer gives it away");
}

#[test]
fn a_group_gives_its_members_access_while_they_are_in_it() {
    let dir = TempDir::new("teams-groups");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();
    let (mut ada, mut bob, mut carol, org) = org(addr);
    assert!(refused(ask(&mut bob, Admin::CreateGroup { org: org.clone(), name: "Ingeniería".into() })), "a member doesn't make groups");
    let group = match ask(&mut ada, Admin::CreateGroup { org: org.clone(), name: "Ingeniería".into() }) {
        AdminReply::Groups(g) => g[0].id.clone(),
        other => panic!("{other:?}"),
    };
    ask(&mut ada, Admin::SetGroupMembers { org: org.clone(), group: group.clone(), emails: vec!["Bob@example.test".into()] });
    let file = publish(&mut ada, "Planos");
    match ask(&mut ada, Admin::ShareWithGroup { file: file.clone(), org: org.clone(), group: group.clone(), access: Some(Access::Comment) }) {
        AdminReply::Sharing(s) => assert!(s.people.iter().any(|p| p.email == "Ingeniería" && !p.group.is_empty())),
        other => panic!("{other:?}"),
    }
    let (access, token) = open(&mut bob, &file).unwrap();
    assert_eq!(access, Access::Comment);
    assert!(matches!(ask(&mut bob, Admin::SharedWithMe), AdminReply::Files(f) if f.iter().any(|f| f.id == file)));
    assert_eq!(open(&mut carol, &file), None, "not in the group");
    let mut bob_app = join(addr, &file, &token);

    // Carol in, Bob out: Bob is disconnected at once, Carol gets in.
    ask(&mut ada, Admin::SetGroupMembers { org: org.clone(), group: group.clone(), emails: vec!["carol@example.test".into()] });
    pump(&mut [&mut bob_app], "Bob out", |s| s[0].live().status != Status::Live);
    assert_eq!(open(&mut bob, &file), None);
    assert_eq!(open(&mut carol, &file).map(|o| o.0), Some(Access::Comment));

    // The group deleted: what was shared with it goes.
    ask(&mut ada, Admin::DeleteGroup { org: org.clone(), group });
    assert_eq!(open(&mut carol, &file), None);

    // Ada (owner) reads what was done; a member doesn't.
    match ask(&mut ada, Admin::Audit { org: org.clone() }) {
        AdminReply::Audit(entries) => {
            let actions: Vec<&str> = entries.iter().map(|e| e.action.as_str()).collect();
            for a in ["createOrg", "invite", "createGroup", "setGroupMembers", "deleteGroup"] {
                assert!(actions.contains(&a), "{a} recorded: {actions:?}");
            }
            assert!(entries.iter().all(|e| !e.detail.contains("token")));
            assert!(entries.windows(2).all(|w| w[0].at >= w[1].at), "newest first");
        }
        other => panic!("{other:?}"),
    }
    assert!(refused(ask(&mut bob, Admin::Audit { org })));
}
