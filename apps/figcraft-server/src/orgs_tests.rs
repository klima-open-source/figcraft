//! Organizations against a real server: who may do what by role, invitations taken up when the
//! invited person signs in, an organization always keeping an owner, and everything kept across a
//! restart.

use figcraft_collab::message::{Admin, AdminReply, OrgDetail, Role};
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::test_util::{Raw, TempDir, config};

fn org(reply: AdminReply) -> OrgDetail {
    match reply {
        AdminReply::Org(d) => *d,
        other => panic!("expected an organization, got {other:?}"),
    }
}

fn refused(reply: AdminReply) -> bool {
    matches!(reply, AdminReply::Failed { .. })
}

fn role_of(d: &OrgDetail, email: &str) -> Option<Role> {
    d.members.iter().find(|m| m.email == email).map(|m| m.role)
}

fn person(addr: std::net::SocketAddr, who: &str) -> Raw {
    signed_in(addr, &token(who, json!({})))
}

#[test]
fn roles_decide_who_manages_an_organization() {
    let dir = TempDir::new("orgs-roles");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();
    let mut ada = person(addr, "ada");
    let made = org(ask(&mut ada, Admin::CreateOrg { name: "Unergy".into() }));
    let id = made.info.id.clone();
    assert_eq!(made.info.role, Role::Owner);
    let invite = |raw: &mut Raw, email: &str, role| ask(raw, Admin::Invite { org: id.clone(), email: email.into(), role });
    org(invite(&mut ada, "Bob@Example.test", Role::Member));
    let d = org(invite(&mut ada, "carol@example.test", Role::Admin));
    assert!(d.members.iter().any(|m| m.email == "bob@example.test" && m.pending), "an invitation waits for its person");

    // Bob signs in: the invitation is his, as a member, who sees the organization but manages nothing.
    let mut bob = person(addr, "bob");
    match ask(&mut bob, Admin::Orgs) {
        AdminReply::Orgs(list) => assert_eq!((list.len(), list[0].role), (1, Role::Member)),
        other => panic!("{other:?}"),
    }
    assert!(!org(ask(&mut bob, Admin::OrgDetail { org: id.clone() })).members.iter().any(|m| m.email == "bob@example.test" && m.pending));
    assert!(refused(invite(&mut bob, "eve@example.test", Role::Member)), "a member can't invite");
    assert!(refused(ask(&mut bob, Admin::RemoveMember { org: id.clone(), email: "ada@example.test".into() })));

    // Carol, an admin, invites and removes members, but neither touches the owner nor makes owners.
    let mut carol = person(addr, "carol");
    org(invite(&mut carol, "dan@example.test", Role::Guest));
    org(ask(&mut carol, Admin::RemoveMember { org: id.clone(), email: "dan@example.test".into() }));
    assert!(refused(invite(&mut carol, "erin@example.test", Role::Owner)), "only an owner makes owners");
    assert!(refused(ask(&mut carol, Admin::SetRole { org: id.clone(), email: "carol@example.test".into(), role: Role::Owner })));
    assert!(refused(ask(&mut carol, Admin::SetRole { org: id.clone(), email: "ada@example.test".into(), role: Role::Member })));
    assert!(refused(ask(&mut carol, Admin::DeleteOrg { org: id.clone() })), "only an owner deletes it");

    // Someone outside sees nothing of it.
    let mut eve = person(addr, "eve");
    assert!(refused(ask(&mut eve, Admin::OrgDetail { org: id.clone() })));
    match ask(&mut eve, Admin::Orgs) {
        AdminReply::Orgs(list) => assert!(list.is_empty()),
        other => panic!("{other:?}"),
    }

    // Bob leaves on his own.
    assert_eq!(ask(&mut bob, Admin::RemoveMember { org: id.clone(), email: "bob@example.test".into() }), AdminReply::Done);
    assert_eq!(role_of(&org(ask(&mut ada, Admin::OrgDetail { org: id })), "bob@example.test"), None);
}

#[test]
fn an_organization_keeps_an_owner_and_outlasts_a_restart() {
    let dir = TempDir::new("orgs-owner");
    let mut server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let mut ada = person(server.addr(), "ada");
    let id = org(ask(&mut ada, Admin::CreateOrg { name: "Klima".into() })).info.id;
    assert!(refused(ask(&mut ada, Admin::RemoveMember { org: id.clone(), email: "ada@example.test".into() })), "the last owner can't leave");
    assert!(refused(ask(&mut ada, Admin::SetRole { org: id.clone(), email: "ada@example.test".into(), role: Role::Admin })));
    org(ask(&mut ada, Admin::Invite { org: id.clone(), email: "bob@example.test".into(), role: Role::Owner }));
    // With a second owner, the first may step down.
    let d = org(ask(&mut ada, Admin::SetRole { org: id.clone(), email: "ada@example.test".into(), role: Role::Admin }));
    assert_eq!(role_of(&d, "ada@example.test"), Some(Role::Admin));

    drop(ada);
    server.stop();
    drop(server);
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let mut bob = person(server.addr(), "bob");
    let d = org(ask(&mut bob, Admin::OrgDetail { org: id.clone() }));
    assert_eq!((d.info.name.as_str(), d.info.role), ("Klima", Role::Owner), "kept across a restart");
    assert_eq!(ask(&mut bob, Admin::DeleteOrg { org: id.clone() }), AdminReply::Done);
    assert!(refused(ask(&mut bob, Admin::OrgDetail { org: id })));
}
