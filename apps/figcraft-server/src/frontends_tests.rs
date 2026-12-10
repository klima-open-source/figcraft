//! An organization's frontends against a real server: its owners and admins add, change and
//! remove them, its members only read them, and what a frontend keeps stays within its caps.

use figcraft_collab::message::{Admin, AdminReply, Frontend, MAX_FRONTEND_SKILL, MAX_FRONTENDS, Role};
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::test_util::{Raw, TempDir, config};

fn person(addr: std::net::SocketAddr, who: &str) -> Raw {
    signed_in(addr, &token(who, json!({})))
}

fn web(name: &str) -> Frontend {
    Frontend {
        name: name.into(),
        stack: "Nuxt 3 + Tailwind".into(),
        repo: "https://gitlab.com/unergy/web".into(),
        skill: "Use the components in `components/ui`.".into(),
        mappings: r#"{"version": 1, "links": [{"component": "Button", "language": "vue", "name": "UiButton", "template": "<UiButton />"}]}"#.into(),
        ..Default::default()
    }
}

fn refused(r: AdminReply) -> bool {
    matches!(r, AdminReply::Failed { .. })
}

#[test]
fn owners_and_admins_keep_the_frontends_members_read_them() {
    let dir = TempDir::new("frontends");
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
    let save = |raw: &mut Raw, f: Frontend| ask(raw, Admin::SaveFrontend { org: org.clone(), frontend: f });

    // A member can't add one; an admin can, and it gets an id.
    assert!(refused(save(&mut bob, web("Web"))), "members only read them");
    let id = match save(&mut carol, web("Web")) {
        AdminReply::Frontends(d) => {
            assert!(d.editable);
            assert_eq!(d.frontends.len(), 1);
            assert!(!d.frontends[0].id.is_empty());
            d.frontends[0].id.clone()
        }
        other => panic!("{other:?}"),
    };
    // Members read them, skill and mappings included.
    match ask(&mut bob, Admin::Frontends { org: org.clone() }) {
        AdminReply::Frontends(d) => {
            assert!(!d.editable);
            assert_eq!(d.frontends[0].skill, web("Web").skill);
            assert!(d.frontends[0].mappings.contains("UiButton"));
        }
        other => panic!("{other:?}"),
    }
    // Changed by its id; a second one of the same name, bad mappings, a long skill or a bad
    // repository are refused.
    let mut changed = web("Web");
    changed.id.clone_from(&id);
    changed.stack = "Nuxt 4".into();
    assert!(matches!(save(&mut ada, changed), AdminReply::Frontends(d) if d.frontends.len() == 1 && d.frontends[0].stack == "Nuxt 4"));
    assert!(refused(save(&mut ada, web("web"))), "names are unique");
    assert!(refused(save(&mut ada, Frontend { mappings: "{\"links\": [{}]}".into(), ..web("Móvil") })));
    assert!(refused(save(&mut ada, Frontend { skill: "x".repeat(MAX_FRONTEND_SKILL + 1), ..web("Móvil") })));
    assert!(refused(save(&mut ada, Frontend { repo: "file:///etc".into(), ..web("Móvil") })));
    // At most MAX_FRONTENDS.
    for i in 1..MAX_FRONTENDS {
        assert!(!refused(save(&mut ada, Frontend { mappings: String::new(), ..web(&format!("App {i}")) })));
    }
    assert!(refused(save(&mut ada, web("One too many"))));
    // Removed by its owners and admins only.
    assert!(refused(ask(&mut bob, Admin::DeleteFrontend { org: org.clone(), frontend: id.clone() })));
    assert!(
        matches!(ask(&mut carol, Admin::DeleteFrontend { org: org.clone(), frontend: id }), AdminReply::Frontends(d) if d.frontends.len() == MAX_FRONTENDS - 1)
    );
    let outsider = &mut person(addr, "eve");
    assert!(refused(ask(outsider, Admin::Frontends { org })), "outsiders don't see them");
}
