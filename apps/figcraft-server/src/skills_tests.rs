//! An organization's skills against a real server: its owners and admins upload and remove them,
//! its members read them, the server reads each package itself, and the list stays within its cap.

use base64::Engine as _;
use figcraft_collab::message::{Admin, AdminReply, MAX_ORG_SKILLS, Role};
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::test_util::{Raw, TempDir, config};

fn person(addr: std::net::SocketAddr, who: &str) -> Raw {
    signed_in(addr, &token(who, json!({})))
}

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s)
}

fn skill_md(name: &str, body: &str) -> String {
    b64(&format!("---\nname: {name}\ndescription: Implement a design in the {name} app.\n---\n{body}\n"))
}

fn refused(r: AdminReply) -> bool {
    matches!(r, AdminReply::Failed { .. })
}

#[test]
fn owners_and_admins_keep_the_skills_members_read_them() {
    let dir = TempDir::new("org-skills");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();
    let mut ada = person(addr, "ada");
    let org = match ask(&mut ada, Admin::CreateOrg { name: "Unergy".into() }) {
        AdminReply::Org(d) => d.info.id,
        other => panic!("{other:?}"),
    };
    for (who, role) in [("bob", Role::Member), ("carol", Role::Admin)] {
        ask(&mut ada, Admin::Invite { org: org.clone(), email: format!("{who}@example.test"), role });
    }
    let (mut bob, mut carol) = (person(addr, "bob"), person(addr, "carol"));
    for raw in [&mut bob, &mut carol] {
        ask(raw, Admin::Orgs);
    }
    let upload = |raw: &mut Raw, data: String| ask(raw, Admin::UploadSkill { org: org.clone(), file: "web.skill".into(), data });

    assert!(refused(upload(&mut bob, skill_md("Web", "x"))), "members only read them");
    let id = match upload(&mut carol, skill_md("Web", "Use `components/ui`.")) {
        AdminReply::OrgSkills(d) => {
            assert!(d.editable && d.skills.len() == 1 && !d.skills[0].id.is_empty());
            d.skills[0].id.clone()
        }
        other => panic!("{other:?}"),
    };
    // The same name replaces it in place; members read it, instructions included.
    let replaced = upload(&mut ada, skill_md("web", "Pages go under `pages/`."));
    assert!(matches!(&replaced, AdminReply::OrgSkills(d) if d.skills.len() == 1 && d.skills[0].id == id), "{replaced:?}");
    match ask(&mut bob, Admin::OrgSkill { org: org.clone(), skill: "WEB".into() }) {
        AdminReply::OrgSkill(p) => assert_eq!(p.info.instructions, "Pages go under `pages/`."),
        other => panic!("{other:?}"),
    }
    // The server reads the package itself: what isn't a skill is refused.
    assert!(refused(upload(&mut ada, b64("no header"))));
    assert!(refused(upload(&mut ada, "not base64 !".into())));
    // At most MAX_ORG_SKILLS.
    for i in 1..MAX_ORG_SKILLS {
        assert!(!refused(upload(&mut ada, skill_md(&format!("App {i}"), "x"))));
    }
    assert!(refused(upload(&mut ada, skill_md("One too many", "x"))));
    // Removed by its owners and admins only; an outsider doesn't see them.
    assert!(refused(ask(&mut bob, Admin::DeleteSkill { org: org.clone(), skill: id.clone() })));
    let left = ask(&mut carol, Admin::DeleteSkill { org: org.clone(), skill: id });
    assert!(matches!(&left, AdminReply::OrgSkills(d) if d.skills.len() == MAX_ORG_SKILLS - 1), "{left:?}");
    assert!(refused(ask(&mut person(addr, "eve"), Admin::OrgSkills { org: org.clone() })), "outsiders don't see them");
    // Deleting the organization takes its skills' files with it.
    assert!(dir.path().join("org-skills").join(&org).exists());
    ask(&mut ada, Admin::DeleteOrg { org: org.clone() });
    assert!(!dir.path().join("org-skills").join(&org).exists());
}

/// An organization a server kept with frontends (before skills) still loads.
#[test]
fn an_organization_kept_with_frontends_still_loads() {
    let dir = TempDir::new("org-frontends-kept");
    let orgs = json!([{"id": "o1", "name": "Unergy", "created": 1,
        "members": [{"id": "ada", "email": "ada@example.test", "role": "owner", "added": 1}],
        "frontends": [{"id": "f1", "name": "Web", "stack": "", "repo": "", "skill": "", "mappings": ""}]}]);
    std::fs::write(dir.path().join(crate::store::ORGS), serde_json::to_vec(&orgs).unwrap()).unwrap();
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let mut ada = person(server.addr(), "ada");
    let skills = ask(&mut ada, Admin::OrgSkills { org: "o1".into() });
    assert!(matches!(&skills, AdminReply::OrgSkills(d) if d.skills.is_empty()), "{skills:?}");
}
