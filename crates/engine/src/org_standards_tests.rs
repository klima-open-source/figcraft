//! An agent in an organization's file keeps following its design system once the design system
//! last asked for is older than a minute and can't be asked for again (an agent's work reaches no
//! server; a server that is away).

use figcraft_collab::message::{OrgDesign, OrgDocs, OrgLibrary};
use serde_json::json;

use crate::Session;

#[test]
fn the_design_system_last_asked_for_stands_when_it_cant_be_asked_again() {
    let mut s = Session::new();
    let uid = s.ds().unwrap().uid;
    let (server, org) = ("wss://kligma.example/".to_string(), "o1".to_string());
    s.doc_orgs.insert(uid, (server.clone(), org.clone()));
    let design = OrgDesign {
        org: org.clone(),
        library: Some(OrgLibrary { file: "f1".into(), name: "Gandalf".into(), version: 1 }),
        review: Default::default(),
        editable: false,
        choices: Vec::new(),
        docs: OrgDocs { guidelines: "Use the library's components.".into(), ..OrgDocs::default() },
    };
    // Asked for a while ago; no link to the server now.
    let old = web_time::Instant::now().checked_sub(std::time::Duration::from_secs(3600)).unwrap();
    s.org_designs.insert((server, org.clone()), (old, design));
    let standards = s.execute("org.standards", &json!({})).unwrap();
    assert_eq!(standards["org"], org.as_str(), "{standards}");
    assert_eq!(standards["library"]["name"], "Gandalf");
    assert!(standards["text"].as_str().is_some_and(|t| t.contains("Use the library's components.")), "{standards}");
}
