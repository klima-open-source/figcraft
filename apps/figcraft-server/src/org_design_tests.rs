//! An organization's design system against a real server: its owners and admins set it, its
//! members only read it, and the official library has to be a file of its own projects with a
//! team library under it.

use figcraft_collab::message::{Access, Admin, AdminReply, OrgDocs, Role};
use figcraft_doc::{DesignPreset, DesignReview};
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::test_util::{Raw, TempDir, config, snapshot};

fn person(addr: std::net::SocketAddr, who: &str) -> Raw {
    signed_in(addr, &token(who, json!({})))
}

fn publish(raw: &mut Raw, name: &str) -> String {
    match ask(raw, Admin::Publish { name: name.into(), snapshot: snapshot(name) }) {
        AdminReply::Published { file, .. } => file.id,
        other => panic!("{other:?}"),
    }
}

fn guide(url: &str, guidelines: &str) -> OrgDocs {
    OrgDocs { url: url.into(), label: "Guía".into(), guidelines: guidelines.into() }
}

/// What `set` (an owner setting the design system with these docs) refuses and keeps.
fn docs_are_checked(mut set: impl FnMut(OrgDocs) -> AdminReply) {
    for bad in [guide("http://design.example.test", ""), guide("javascript:alert(1)", ""), guide("https://", ""), guide("https://a b", "")] {
        assert!(matches!(set(bad.clone()), AdminReply::Failed { .. }), "{bad:?}");
    }
    let long = "x".repeat(figcraft_collab::message::MAX_ORG_GUIDELINES + 1);
    assert!(matches!(set(guide("https://design.example.test", &long)), AdminReply::Failed { .. }));
    let kept = set(guide("https://design.example.test/kit", "Buttons say what they do."));
    assert!(matches!(&kept, AdminReply::OrgDesign(d) if d.docs.url == "https://design.example.test/kit"), "{kept:?}");
}

fn strict() -> DesignReview {
    DesignReview { preset: DesignPreset::Strict, grid: 8.0, radii: vec![8.0, 16.0], ..Default::default() }
}

#[test]
fn owners_and_admins_set_the_design_system_members_read_it() {
    let dir = TempDir::new("org-design");
    let cfg = config(dir.path());
    let mut server = crate::start_with(&cfg, Some(verifier())).unwrap();
    let addr = server.addr();
    let mut ada = person(addr, "ada");
    let org = match ask(&mut ada, Admin::CreateOrg { name: "Unergy".into() }) {
        AdminReply::Org(d) => d.info.id,
        other => panic!("{other:?}"),
    };
    for (who, role) in [("bob", Role::Member), ("carol", Role::Admin)] {
        ask(&mut ada, Admin::Invite { org: org.clone(), email: format!("{who}@example.test"), role });
    }
    let project = match ask(&mut ada, Admin::CreateProject { org: org.clone(), name: "Marca".into(), access: Some(Access::View) }) {
        AdminReply::Projects(p) => p[0].id.clone(),
        other => panic!("{other:?}"),
    };
    let (kit, loose, plain) = (publish(&mut ada, "Kit"), publish(&mut ada, "Suelto"), publish(&mut ada, "Plano"));
    for file in [&kit, &plain] {
        assert_eq!(ask(&mut ada, Admin::MoveFile { file: file.clone(), org: org.clone(), project: project.clone() }), AdminReply::Done);
    }
    // A team library under the kit and the loose file (published while the server is stopped).
    server.stop();
    drop(server);
    {
        let mut store = crate::store::Store::open(dir.path(), cfg.store()).unwrap();
        for file in [&kit, &loose] {
            store.publish_library(file, &crate::hardening_tests::archive(0, 0)).unwrap();
        }
    }
    let server = crate::start_with(&cfg, Some(verifier())).unwrap();
    let addr = server.addr();
    let (mut ada, mut bob, mut carol) = (person(addr, "ada"), person(addr, "bob"), person(addr, "carol"));
    for raw in [&mut bob, &mut carol] {
        ask(raw, Admin::Orgs);
    }
    let set_with = |raw: &mut Raw, library: &str, review: DesignReview, docs: OrgDocs| {
        ask(raw, Admin::SetOrgDesignSystem { org: org.clone(), library: Some(library.into()), review, docs })
    };
    let set = |raw: &mut Raw, library: &str, review: DesignReview| set_with(raw, library, review, OrgDocs::default());

    // Not a file of the organization, or no library under it: refused.
    assert!(matches!(set(&mut ada, &loose, strict()), AdminReply::Failed { .. }), "outside the organization");
    assert!(matches!(set(&mut ada, &plain, strict()), AdminReply::Failed { .. }), "no library under it");
    // Review rules past a file's limits: refused.
    let huge = DesignReview { radii: vec![4.0; figcraft_doc::MAX_RADII + 1], ..Default::default() };
    assert!(matches!(set(&mut ada, &kit, huge), AdminReply::Failed { .. }));
    // A member can't; an admin can.
    assert!(matches!(set(&mut bob, &kit, strict()), AdminReply::Failed { .. }), "members only read it");
    // Documentation is an https:// address; the guidelines have a cap.
    docs_are_checked(|docs| set_with(&mut ada, &kit, strict(), docs));
    match set_with(&mut carol, &kit, strict(), guide("https://design.example.test/kit", "Buttons say what they do.")) {
        AdminReply::OrgDesign(d) => {
            assert_eq!(d.library.as_ref().map(|l| (l.file.as_str(), l.name.as_str())), Some((kit.as_str(), "Kit")));
            assert!(d.library.as_ref().is_some_and(|l| l.version > 0), "{d:?}");
            assert!(d.editable);
            let choices: Vec<&str> = d.choices.iter().map(|c| c.file.as_str()).collect();
            assert_eq!(choices, [kit.as_str()], "only the organization's files with a library are offered");
        }
        other => panic!("{other:?}"),
    }
    match ask(&mut bob, Admin::OrgDesignSystem { org: org.clone() }) {
        AdminReply::OrgDesign(d) => {
            assert_eq!(d.review, strict(), "members read the rules");
            assert_eq!(d.docs.guidelines, "Buttons say what they do.", "and the guidelines");
            assert!(!d.editable && d.choices.is_empty(), "and can't change them");
        }
        other => panic!("{other:?}"),
    }
    let outsider = &mut person(addr, "eve");
    assert!(matches!(ask(outsider, Admin::OrgDesignSystem { org }), AdminReply::Failed { .. }), "outsiders don't see it");
}
