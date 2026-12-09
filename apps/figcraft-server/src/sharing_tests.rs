//! Sharing a file with people against a real server: by email address with an access level, and
//! with everyone signed in; each person opens the file with a personal link for the most they may
//! do, and loses it (disconnected at once) when that changes: a grant lowered or removed, the
//! general access restricted, or their membership in the file's organization ended.

use figcraft_collab::message::{Access, Admin, AdminReply, FileSharing, Role};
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

fn sharing(reply: AdminReply) -> FileSharing {
    match reply {
        AdminReply::Sharing(s) => *s,
        other => panic!("expected sharing, got {other:?}"),
    }
}

fn open(raw: &mut Raw, file: &str) -> Option<(Access, String)> {
    match ask(raw, Admin::OpenFile { file: file.into() }) {
        AdminReply::Link(l) => Some((l.link.access, l.token)),
        _ => None,
    }
}

fn share(raw: &mut Raw, file: &str, email: &str, access: Option<Access>) -> AdminReply {
    ask(raw, Admin::ShareWith { file: file.into(), email: email.into(), access })
}

/// Join `file` with `token` as an app would; live once the document arrived.
fn join(addr: std::net::SocketAddr, file: &str, token: &str, name: &str) -> Session {
    let mut s = session(name);
    s.execute("collab.join", &json!({"link": format!("figcraft://join?server=ws://{addr}/&file={file}&token={token}")})).unwrap();
    pump(&mut [&mut s], "in the file", |s| s[0].live().status == Status::Live && s[0].live().syncing());
    s
}

fn gone(s: &mut Session) {
    pump(&mut [s], "disconnected", |s| s[0].live().status != Status::Live);
}

#[test]
fn people_get_what_the_file_is_shared_with_them_and_lose_it_at_once() {
    let dir = TempDir::new("sharing-people");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();
    let (mut ada, mut bob, mut carol) = (person(addr, "ada"), person(addr, "bob"), person(addr, "carol"));
    let file = publish(&mut ada, "Planos");
    assert_eq!(open(&mut bob, &file), None, "restricted: only its owner gets in");

    let s = sharing(share(&mut ada, &file, "Bob@example.test", Some(Access::View)));
    assert!(s.people.iter().any(|p| p.email == "bob@example.test" && p.pending && p.access == Access::View));
    assert!(matches!(ask(&mut bob, Admin::SharedWithMe), AdminReply::Files(f) if f.iter().any(|f| f.id == file)));
    let (access, view_token) = open(&mut bob, &file).unwrap();
    assert_eq!(access, Access::View);
    assert!(!sharing(ask(&mut ada, Admin::FileSharing { file: file.clone() })).people[0].pending, "taken up when Bob opened it");
    assert!(matches!(share(&mut bob, &file, "carol@example.test", Some(Access::View)), AdminReply::Failed { .. }), "a viewer doesn't share");
    let mut bob_app = join(addr, &file, &view_token, "Bob");

    // Raised to edit: his view link goes (he opens again and edits), and an editor shares too.
    sharing(share(&mut ada, &file, "bob@example.test", Some(Access::Edit)));
    gone(&mut bob_app);
    assert_eq!(open(&mut bob, &file).map(|o| o.0), Some(Access::Edit));
    sharing(share(&mut bob, &file, "carol@example.test", Some(Access::Comment)));
    let (_, carol_token) = open(&mut carol, &file).unwrap();
    let mut carol_app = join(addr, &file, &carol_token, "Carol");

    // No longer shared with Carol: out at once, and she can't open it again.
    sharing(share(&mut ada, &file, "carol@example.test", None));
    gone(&mut carol_app);
    assert_eq!(open(&mut carol, &file), None);
    assert!(matches!(share(&mut ada, &file, "ada@example.test", Some(Access::View)), AdminReply::Failed { .. }), "the owner always edits");
}

#[test]
fn general_access_lets_everyone_signed_in_open_it_until_it_is_restricted() {
    let dir = TempDir::new("sharing-general");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();
    let (mut ada, mut eve) = (person(addr, "ada"), person(addr, "eve"));
    let file = publish(&mut ada, "Manual");
    let s = sharing(ask(&mut ada, Admin::SetGeneralAccess { file: file.clone(), access: Some(Access::View) }));
    assert_eq!(s.general, Some(Access::View));
    let (access, token) = open(&mut eve, &file).unwrap();
    assert_eq!(access, Access::View);
    let mut eve_app = join(addr, &file, &token, "Eve");
    assert!(
        matches!(ask(&mut eve, Admin::SetGeneralAccess { file: file.clone(), access: None }), AdminReply::Failed { .. }),
        "only editors change it"
    );
    sharing(ask(&mut ada, Admin::SetGeneralAccess { file: file.clone(), access: None }));
    gone(&mut eve_app);
    assert_eq!(open(&mut eve, &file), None);
}

#[test]
fn leaving_the_organization_takes_away_its_projects_files_at_once() {
    let dir = TempDir::new("sharing-org");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();
    let (mut ada, mut bob) = (person(addr, "ada"), person(addr, "bob"));
    let org = match ask(&mut ada, Admin::CreateOrg { name: "Unergy".into() }) {
        AdminReply::Org(d) => d.info.id,
        other => panic!("{other:?}"),
    };
    ask(&mut ada, Admin::Invite { org: org.clone(), email: "bob@example.test".into(), role: Role::Member });
    ask(&mut bob, Admin::Orgs);
    let project = match ask(&mut ada, Admin::CreateProject { org: org.clone(), name: "Plantas".into(), access: Some(Access::Edit) }) {
        AdminReply::Projects(p) => p[0].id.clone(),
        other => panic!("{other:?}"),
    };
    let file = publish(&mut ada, "Planos");
    ask(&mut ada, Admin::MoveFile { file: file.clone(), org: org.clone(), project });
    let (access, token) = open(&mut bob, &file).unwrap();
    assert_eq!(access, Access::Edit);
    let mut bob_app = join(addr, &file, &token, "Bob");

    // Bob made a guest: projects give guests nothing, so he is out.
    ask(&mut ada, Admin::SetRole { org: org.clone(), email: "bob@example.test".into(), role: Role::Guest });
    gone(&mut bob_app);
    assert_eq!(open(&mut bob, &file), None);
    // Back as a member, then removed from the organization: out again.
    ask(&mut ada, Admin::SetRole { org: org.clone(), email: "bob@example.test".into(), role: Role::Member });
    let (_, token) = open(&mut bob, &file).unwrap();
    let mut bob_app = join(addr, &file, &token, "Bob");
    ask(&mut ada, Admin::RemoveMember { org, email: "bob@example.test".into() });
    gone(&mut bob_app);
    assert_eq!(open(&mut bob, &file), None);
}
