//! An organization's design system: its official library (a file of one of its projects with a
//! team library under it) and the review rules its files follow (`design.configure`). Its owners
//! and admins set it (`org.setDesignSystem`); every member's app applies it to the files they
//! open from the organization's projects (`project.open` with `org`) or when asked
//! (`org.applyDesignSystem`): the library is turned on through `library.add` and the rules through
//! `design.configure`, each its own undo step, and only rules a file has none of its own.
//!
//! The library is kept in the document as `figcraft://join?server=…&file=…&org=…`, a link with
//! no token: whoever opens the file reaches it with their own account, which the server gives a
//! personal link to (as it does for a project's files). The personal link is kept in memory only.

use figcraft_collab::message::{Admin, AdminReply, OrgDesign};
use figcraft_doc::DesignReview;
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::online::plain_server;
use crate::orgs::as_me;
use crate::params::{get, req_string};
use crate::{EngineError, Result, Session, bad, spec};

/// The link a document keeps for the official library `file` of organization `org` on `server`.
pub fn org_link(server: &str, file: &str, org: &str) -> String {
    format!("figcraft://join?server={}&file={file}&org={org}", plain_server(server))
}

/// `key`'s value in `link`'s query.
fn query<'a>(link: &'a str, key: &str) -> Option<&'a str> {
    let (_, q) = link.split_once('?')?;
    q.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}

/// Whether `path` is an organization's library link ([`org_link`]): it names an organization and
/// holds no token.
pub fn is_org_link(path: &str) -> bool {
    path.trim_start().to_ascii_lowercase().starts_with("figcraft://join?") && query(path, "org").is_some() && query(path, "token").is_none()
}

impl Session {
    /// The link a team library request goes out with: `path` itself, or for an organization's
    /// library ([`is_org_link`]) your personal link to it, asked of its server once a session.
    pub(crate) fn library_net_link(&mut self, path: &str) -> Result<String> {
        const CMD: &str = "library";
        if !is_org_link(path) {
            return Ok(path.to_string());
        }
        if let Some(link) = self.libraries.org_links.get(path) {
            return Ok(link.clone());
        }
        let (Some(server), Some(file)) = (query(path, "server"), query(path, "file")) else {
            return Err(bad(CMD, "the organization's library link names no server or file"));
        };
        let (server, file) = (server.to_string(), file.to_string());
        let token = self
            .account_access(CMD, &server)
            .map_err(|e| EngineError::Other(format!("the organization's library is reached with your account: sign in to {server} ({e})")))?;
        let reply = crate::account::ask(self, &server, &token, Some(Admin::OpenProjectFile { file: file.clone() }))?.1;
        let link = match reply {
            Some(AdminReply::Link(l)) => format!("figcraft://join?server={server}&file={file}&token={}", l.token),
            Some(AdminReply::Failed { reason }) => return Err(EngineError::Other(format!("the organization's library: {reason}"))),
            _ => return Err(EngineError::Other(format!("{server} didn't give a link to the organization's library"))),
        };
        self.libraries.org_links.insert(path.to_string(), link.clone());
        Ok(link)
    }
}

fn design_json(server: &str, d: &OrgDesign) -> Value {
    json!({
        "server": server,
        "org": d.org,
        "library": d.library.as_ref().map(|l| json!({"file": l.file, "name": l.name, "version": l.version, "link": org_link(server, &l.file, &d.org)})),
        "review": crate::design::settings_json(&d.review),
        "editable": d.editable,
        "choices": d.choices.iter().map(|c| json!({"file": c.file, "name": c.name, "version": c.version})).collect::<Vec<_>>(),
    })
}

/// `org`'s design system as you see it, and its server.
fn fetch(s: &mut Session, cmd: &str, p: &Value) -> Result<(String, OrgDesign)> {
    let org = req_string(cmd, p, "org")?;
    match as_me(s, cmd, p, Admin::OrgDesignSystem { org })? {
        (server, AdminReply::OrgDesign(d)) => Ok((server, *d)),
        (server, _) => Err(bad(cmd, format!("{server} doesn't keep design systems (update the server)"))),
    }
}

fn design_system(s: &mut Session, p: &Value) -> Result<Value> {
    let (server, d) = fetch(s, "org.designSystem", p)?;
    Ok(design_json(&server, &d))
}

fn set_design_system(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.setDesignSystem";
    let (_, current) = fetch(s, CMD, p)?;
    let library = match get(p, "library") {
        None => current.library.map(|l| l.file),
        Some(Value::Null) => None,
        Some(Value::String(f)) if f.trim().is_empty() => None,
        Some(Value::String(f)) => Some(f.trim().to_string()),
        Some(_) => return Err(bad(CMD, "`library` is a file id of one of the organization's projects, or null")),
    };
    let review = match get(p, "review") {
        None => current.review,
        Some(v @ Value::Object(_)) => crate::design::review_from(DesignReview::default(), v)?,
        Some(_) => return Err(bad(CMD, "`review` is an object with design.configure's settings (preset, grid, radii, brand, disabled)")),
    };
    let org = req_string(CMD, p, "org")?;
    match as_me(s, CMD, p, Admin::SetOrgDesignSystem { org, library, review })? {
        (server, AdminReply::OrgDesign(d)) => Ok(design_json(&server, &d)),
        (server, _) => Err(bad(CMD, format!("{server} doesn't keep design systems (update the server)"))),
    }
}

/// Apply `d` (on `server`) to the active document: its library turned on, its rules when the
/// file has none of its own. What was done.
fn apply(s: &mut Session, server: &str, d: &OrgDesign) -> Result<Value> {
    let mut library = Value::Null;
    if let Some(lib) = &d.library {
        let path = org_link(server, &lib.file, &d.org);
        let enabled = s.doc()?.libraries.enabled.iter().any(|l| l.path == path);
        let added = if enabled {
            false
        } else {
            match s.execute("library.add", &json!({"path": path})) {
                Ok(_) => true,
                // The official library's own file: nothing to turn on.
                Err(EngineError::Disabled(..)) => false,
                Err(e) => return Err(e),
            }
        };
        library = json!({"file": lib.file, "name": lib.name, "added": added});
    }
    let own = !s.doc()?.design_review.is_default();
    let review = if own || d.review.is_default() {
        false
    } else {
        s.execute("design.configure", &crate::design::settings_json(&d.review))?;
        true
    };
    Ok(json!({"server": server, "org": d.org, "library": library, "review": review, "ownReview": own}))
}

fn apply_design_system(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.applyDesignSystem";
    s.doc()?;
    let (server, d) = fetch(s, CMD, p)?;
    apply(s, &server, &d)
}

/// Live session `id` just brought in document `uid`: when it was opened from an organization's
/// project, it follows the organization's design system now (said in the status line, never an
/// error: the file is open either way).
pub(crate) fn joined(s: &mut Session, id: crate::live::SessionId, uid: u64) {
    let Some(at) = s.org_design_pending.iter().position(|(sid, ..)| *sid == id) else { return };
    let (_, server, org) = s.org_design_pending.remove(at);
    // The file's organization, for its frontends (`org.frontendSkills`, `org.useFrontend`).
    s.doc_orgs.insert(uid, (server.clone(), org.clone()));
    if s.ds().ok().map(|d| d.uid) != Some(uid) {
        return;
    }
    let p = json!({"org": org, "server": server});
    let done = fetch(s, "org.applyDesignSystem", &p).and_then(|(server, d)| apply(s, &server, &d));
    match done {
        Ok(v) => {
            let added = v["library"]["added"].as_bool().unwrap_or(false);
            let name = v["library"]["name"].as_str().unwrap_or_default().to_string();
            let review = v["review"].as_bool().unwrap_or(false);
            let note = match (added, review) {
                (true, true) => Some(format!("Turned on the organization's library {name} and its review rules")),
                (true, false) => Some(format!("Turned on the organization's library {name}")),
                (false, true) => Some("Applied the organization's review rules".to_string()),
                (false, false) => None,
            };
            if let Some(n) = note {
                s.message = Some(n);
            }
        }
        Err(e) => s.message = Some(format!("Couldn't apply the organization's design system: {e}")),
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "org.designSystem",
            "Organization design system",
            "{org, server?} → {server, org, library: {file, name, version, link} or null, review: {preset, grid, radii, brand, disabled}, editable (you may change it: owners and admins), choices: [{file, name, version}] (the files of its projects with a team library, for those who may change it)}: the official library and review rules the organization's files follow",
            false,
            design_system
        ),
        spec!(
            "org.setDesignSystem",
            "Set organization design system",
            "{org, library? (a file id of one of the organization's projects with a team library published to the server; null: none; missing: unchanged), review? ({preset, grid, radii, brand, disabled} as design.configure; missing: unchanged), server?} → as org.designSystem. Owners and admins",
            false,
            set_design_system
        ),
        spec!(
            "org.applyDesignSystem",
            "Apply organization design system",
            "{org, server?} → {server, org, library: {file, name, added} or null, review (the rules were applied), ownReview (the file has rules of its own, kept)}: turns the organization's library on in this file (library.add) and applies its review rules when the file has none (design.configure), each its own undo step. project.open with `org` does it when the file arrives",
            false,
            apply_design_system
        ),
    ]
}
