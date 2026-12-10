//! An organization's design system: its official library (a file of one of its projects with a
//! team library under it), the review rules its files follow (`design.configure`), where it is
//! documented and the guidelines the rules can't say. Its owners and admins set it
//! (`org.setDesignSystem`, or `org.uploadDesignSystem` with a Kligma file from disk, which becomes
//! a file of one of its projects with its library published); every member's app applies it to the files they
//! open from the organization's projects (`project.open` with `org`) or when asked
//! (`org.applyDesignSystem`): the library is turned on through `library.add` and the rules through
//! `design.configure`, each its own undo step, and only rules a file has none of its own.
//!
//! The library is kept in the document as `figcraft://join?server=…&file=…&org=…`, a link with
//! no token: whoever opens the file reaches it with their own account, which the server gives a
//! personal link to (as it does for a project's files). The personal link is kept in memory only.
//!
//! Agents always work to it in an organization's files: `org.standards` gathers the documentation,
//! guidelines, the official library's components, styles and variables and the review rules, which
//! the MCP server and the in-app agent hand them with the design and after each change
//! ([`standards_text`]).

pub use figcraft_collab::message::MAX_ORG_GUIDELINES;
use figcraft_collab::message::{Admin, AdminReply, OrgDesign, OrgDocs};
use figcraft_doc::DesignReview;
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::online::plain_server;
use crate::orgs::as_me;
use crate::params::{get, req_string, string};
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
        "docs": if d.docs.url.is_empty() { Value::Null } else { json!({"url": d.docs.url, "label": d.docs.label}) },
        "guidelines": d.docs.guidelines,
    })
}

/// How long an organization's design system is taken as last asked for, for agents.
const KEPT_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// `org`'s design system as you see it, and its server.
fn fetch(s: &mut Session, cmd: &str, p: &Value) -> Result<(String, OrgDesign)> {
    let org = req_string(cmd, p, "org")?;
    match as_me(s, cmd, p, Admin::OrgDesignSystem { org })? {
        (server, AdminReply::OrgDesign(d)) => Ok(kept(s, server, *d)),
        (server, _) => Err(bad(cmd, format!("{server} doesn't keep design systems (update the server)"))),
    }
}

/// `d` (of `server`), kept for agents to read without asking again.
fn kept(s: &mut Session, server: String, d: OrgDesign) -> (String, OrgDesign) {
    s.org_designs.insert((server.clone(), d.org.clone()), (web_time::Instant::now(), d.clone()));
    (server, d)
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
    let text = |key: &str, now: &str| -> Result<String> {
        match get(p, key) {
            None => Ok(now.to_string()),
            Some(Value::Null) => Ok(String::new()),
            Some(Value::String(t)) => Ok(t.trim().to_string()),
            Some(_) => Err(bad(CMD, format!("`{key}` is text, or null"))),
        }
    };
    let docs = OrgDocs {
        url: text("docsUrl", &current.docs.url)?,
        label: text("docsLabel", &current.docs.label)?,
        guidelines: text("guidelines", &current.docs.guidelines)?,
    };
    if docs.guidelines.chars().count() > MAX_ORG_GUIDELINES {
        return Err(bad(CMD, format!("the guidelines hold at most {MAX_ORG_GUIDELINES} characters")));
    }
    let org = req_string(CMD, p, "org")?;
    match as_me(s, CMD, p, Admin::SetOrgDesignSystem { org, library, review, docs })? {
        (server, AdminReply::OrgDesign(d)) => {
            let (server, d) = kept(s, server, *d);
            Ok(design_json(&server, &d))
        }
        (server, _) => Err(bad(CMD, format!("{server} doesn't keep design systems (update the server)"))),
    }
}

/// `org.uploadDesignSystem`: a Kligma file from disk becomes a file of one of the organization's
/// projects, its library is published to the server, and it becomes the official library.
fn upload_design_system(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.uploadDesignSystem";
    let path = req_string(CMD, p, "path")?;
    let (org, project) = (req_string(CMD, p, "org")?, req_string(CMD, p, "project")?);
    // The server caps what it keeps of a file; this only keeps a mistake from filling memory.
    let bytes = crate::cmd::file::read_capped(path.trim(), 512 << 20)?;
    let (mut doc, _) = figcraft_format::load_bytes(&bytes).map_err(|e| bad(CMD, format!("{path} isn't a Kligma file that opens: {e}")))?;
    doc.repair();
    if doc.name.trim().is_empty() {
        doc.name = std::path::Path::new(path.trim()).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Design system".into());
    }
    let name = doc.name.clone();
    let snapshot = figcraft_collab::Replica::new(doc.clone()).snapshot().map_err(|e| EngineError::Other(e.to_string()))?;
    let (server, reply) = as_me(s, CMD, p, Admin::Publish { name: name.clone(), snapshot })?;
    let file = match reply {
        AdminReply::Published { file, .. } | AdminReply::Hosted { file, .. } => file.id,
        _ => return Err(bad(CMD, format!("{server} didn't keep the file"))),
    };
    let token = s.account_access(CMD, &server)?;
    let ask = |s: &mut Session, req: Admin| crate::account::ask(s, &server, &token, Some(req)).map(|(_, r)| r);
    let link = match ask(s, Admin::MoveFile { file: file.clone(), org: org.clone(), project: project.clone() })
        .and_then(|_| ask(s, Admin::OpenProjectFile { file: file.clone() }))
    {
        Ok(Some(AdminReply::Link(l))) => format!("figcraft://join?server={server}&file={file}&token={}", l.token),
        Ok(Some(AdminReply::Failed { reason })) => return Err(EngineError::Other(format!("the file couldn't go into the project: {reason}"))),
        Ok(_) => return Err(EngineError::Other(format!("{server} didn't give a link to the file"))),
        Err(e) => return Err(e),
    };
    let published = crate::cmd::library::publish_doc_to_server(s, CMD, &doc, &link)?;
    let mut out = json!({"server": server, "org": org, "project": project, "file": file, "name": name, "library": published});
    match published {
        Some(_) => {
            let set = set_design_system(s, &json!({"org": org, "server": server, "library": file}))?;
            out["designSystem"] = set;
            out["official"] = json!(true);
        }
        // Kept in the project, but there's nothing to make the official library of.
        None => {
            out["official"] = json!(false);
            out["note"] = json!(format!(
                "\"{name}\" has no components, styles or variables to publish: it is in the project, but it isn't the official library"
            ));
        }
    }
    Ok(out)
}

/// The organization the active file was opened from, or the one `p` names, and its server.
fn org_and_server(s: &Session, p: &Value) -> Option<(String, String)> {
    match (string(p, "org").filter(|o| !o.trim().is_empty()), string(p, "server")) {
        (Some(org), Some(server)) => Some((server, org.trim().to_string())),
        (Some(org), None) => s.doc_org().map(|(server, _)| (server, org.trim().to_string())),
        (None, _) => s.doc_org(),
    }
}

/// The design system of `org` on `server`, as last asked for when that was recently, else asked now.
fn design_of(s: &mut Session, cmd: &str, server: &str, org: &str) -> Result<OrgDesign> {
    if let Some((at, d)) = s.org_designs.get(&(server.to_string(), org.to_string()))
        && at.elapsed() < KEPT_FOR
    {
        return Ok(d.clone());
    }
    fetch(s, cmd, &json!({"org": org, "server": server})).map(|(_, d)| d)
}

/// The most assets of each kind the standards list for an agent.
const MAX_LISTED: usize = 200;

/// `org.standards`: what agents follow in a file of an organization.
fn standards(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.standards";
    let Some((server, org)) = org_and_server(s, p) else {
        return Ok(json!({"org": null, "note": "this file wasn't opened from an organization's project: no organization's standards apply"}));
    };
    let d = design_of(s, CMD, &server, &org)?;
    let mut library = Value::Null;
    if let Some(lib) = &d.library {
        let path = org_link(&server, &lib.file, &d.org);
        let enabled = s.doc().ok().and_then(|doc| doc.libraries.enabled.iter().find(|l| l.path == path).map(|l| l.id.clone()));
        let mut l = json!({"file": lib.file, "name": lib.name, "version": lib.version, "enabled": enabled.is_some()});
        if let Some(id) = enabled
            && let Ok(listed) = s.execute("library.list", &json!({"assets": true}))
            && let Some(entry) = listed["libraries"].as_array().and_then(|a| a.iter().find(|e| e["id"] == json!(id)))
        {
            for kind in ["components", "styles", "collections", "variables"] {
                if let Some(items) = entry[kind].as_array() {
                    l[kind] = json!(items.iter().take(MAX_LISTED).cloned().collect::<Vec<_>>());
                }
            }
            l["id"] = json!(id);
        }
        library = l;
    }
    let mut out = json!({
        "server": server,
        "org": d.org,
        "docs": if d.docs.url.is_empty() { Value::Null } else { json!({"url": d.docs.url, "label": d.docs.label}) },
        "guidelines": d.docs.guidelines,
        "library": library,
        "review": crate::design::settings_json(&d.review),
    });
    out["text"] = json!(standards_text(&out));
    Ok(out)
}

/// The most layers `org.check` looks at, the changed ones and what they hold.
const MAX_CHECKED: usize = 500;

/// `org.check`: where the changed layers `ids` (and what they hold) leave the organization's design
/// system: raw colours off its brand palette, corner radii off its scale, text with no text style.
/// What its review rules (`design.audit`) don't say about a single layer.
fn check(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.check";
    let Some((server, org)) = org_and_server(s, p) else { return Ok(json!({"org": null, "findings": []})) };
    let d = design_of(s, CMD, &server, &org)?;
    let ids: Vec<figcraft_doc::NodeId> =
        get(p, "ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(figcraft_doc::NodeId).collect()).unwrap_or_default();
    let doc = s.doc()?;
    let brand: Vec<String> = d.review.brand.iter().map(|c| c.to_hex()).collect();
    let radii = &d.review.radii;
    let mut todo = ids;
    let mut seen = std::collections::HashSet::new();
    let mut findings = Vec::new();
    while let Some(id) = todo.pop() {
        if seen.len() >= MAX_CHECKED || !seen.insert(id) {
            continue;
        }
        let Some(n) = doc.node(id) else { continue };
        todo.extend(n.children.iter().copied());
        let bound = |prefix: &str| n.bound.keys().any(|k| k.starts_with(prefix));
        let mut finding = |rule: &str, message: String| {
            findings.push(json!({"rule": rule, "severity": "medium", "node": id.0, "name": n.name, "message": message}));
        };
        if !brand.is_empty() {
            for (paints, styled, key, what) in
                [(&n.fills, n.styles.fill.is_some(), "fill", "fill"), (&n.strokes, n.styles.stroke.is_some(), "stroke", "stroke")]
            {
                if styled || bound(key) {
                    continue;
                }
                for c in paints.iter().filter_map(|p| p.solid_color()) {
                    let hex = c.to_hex();
                    // Greys (black and white too) aren't accents.
                    let grey = hex.get(0..2) == hex.get(2..4) && hex.get(2..4) == hex.get(4..6);
                    if !grey && !brand.contains(&hex) {
                        finding(
                            "org.palette",
                            format!(
                                "its {what} #{hex} is a raw colour off the organization's brand palette ({}): use one of its library's colour styles or variables",
                                brand.iter().map(|b| format!("#{b}")).collect::<Vec<_>>().join(", ")
                            ),
                        );
                    }
                }
            }
        }
        if !radii.is_empty() && !bound("corner") && !bound("radius") && !bound("topLeft") {
            for r in n.corners.radii.iter().copied().filter(|r| *r > 0.0) {
                if !radii.iter().any(|x| (x - r).abs() < 0.01) {
                    finding(
                        "org.radius",
                        format!(
                            "its corner radius {r} px is off the organization's scale ({} px)",
                            radii.iter().map(f64::to_string).collect::<Vec<_>>().join(", ")
                        ),
                    );
                    break;
                }
            }
        }
        if d.library.is_some() && n.kind.text().is_some() && n.styles.text.is_none() {
            finding("org.textStyle", "its text uses no text style: use one of the organization's library text styles".to_string());
        }
    }
    findings.truncate(100);
    Ok(json!({"org": d.org, "findings": findings}))
}

/// What an agent is told to follow, from an `org.standards` answer (empty when no organization's
/// standards apply).
pub fn standards_text(v: &Value) -> String {
    if v["org"].is_null() {
        return String::new();
    }
    let mut out = String::from(
        "This file belongs to an organization: always follow its design system. Build with its official library's components (library.import, then instance.create; or library.place), its styles (library.applyStyle) and variables (library.importVariable, library.bindVariable) instead of raw values, keep to its review rules, and fix what the `standards` findings after a change report.",
    );
    if let Some(url) = v["docs"]["url"].as_str() {
        let label = v["docs"]["label"].as_str().filter(|l| !l.is_empty()).unwrap_or("its documentation");
        out.push_str(&format!("\nDocumentation ({label}): {url}"));
    }
    if let Some(g) = v["guidelines"].as_str().filter(|g| !g.is_empty()) {
        out.push_str("\nGuidelines:\n");
        out.push_str(g);
    }
    let lib = &v["library"];
    if let Some(name) = lib["name"].as_str() {
        let id = lib["id"].as_str().unwrap_or_default();
        out.push_str(&format!("\nOfficial library: \"{name}\"{}", if id.is_empty() { String::new() } else { format!(" (library id {id})") }));
        if lib["enabled"] != json!(true) {
            out.push_str(" — not on in this file yet: run_command org.applyDesignSystem first");
        }
        let names = |kind: &str| -> Vec<String> {
            lib[kind].as_array().into_iter().flatten().filter_map(|a| Some(format!("\"{}\" ({})", a["name"].as_str()?, a["id"]))).collect()
        };
        for (kind, label) in [("components", "Components"), ("styles", "Styles"), ("variables", "Variables")] {
            let list = names(kind);
            if !list.is_empty() {
                out.push_str(&format!("\n{label}: {}", list.join(", ")));
            }
        }
    }
    let r = &v["review"];
    out.push_str(&format!("\nReview rules: preset {}", r["preset"].as_str().unwrap_or("recommended")));
    if let Some(g) = r["grid"].as_f64().filter(|g| *g > 0.0) {
        out.push_str(&format!(", spacing grid {g} px"));
    }
    for (key, label) in [("radii", "corner radii"), ("brand", "brand colours")] {
        let items: Vec<String> = r[key].as_array().into_iter().flatten().map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string)).collect();
        if !items.is_empty() {
            out.push_str(&format!(", {label} {}", items.join(", ")));
        }
    }
    out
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
    // The file's organization, for its skills (`org.skillBook`, `org.useSkill`).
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
            "{org, server?} → {server, org, library: {file, name, version, link} or null, review: {preset, grid, radii, brand, disabled}, docs: {url, label} or null, guidelines, editable (you may change it: owners and admins), choices: [{file, name, version}] (the files of its projects with a team library, for those who may change it)}: the official library and review rules the organization's files follow",
            false,
            design_system
        ),
        spec!(
            "org.setDesignSystem",
            "Set organization design system",
            "{org, library? (a file id of one of the organization's projects with a team library published to the server; null: none; missing: unchanged), review? ({preset, grid, radii, brand, disabled} as design.configure; missing: unchanged), docsUrl? (an https:// address of its documentation), docsLabel?, guidelines? (Markdown, at most 4000 characters; null clears each), server?} → as org.designSystem. Owners and admins",
            false,
            set_design_system
        ),
        spec!(
            "org.uploadDesignSystem",
            "Upload organization design system",
            "{org, project (one of the organization's projects), path (a Kligma file), server?} → {server, org, project, file, name, library: {id, version, components, styles, collections, variables} or null, official (it is the official library now), note?, designSystem? (as org.designSystem)}: the file goes into the project on the server, its components, styles and variables are published as its team library, and it becomes the organization's official library. A file with nothing to publish stays in the project and isn't made official. Owners and admins",
            false,
            upload_design_system
        ),
        spec!(
            "org.standards",
            "Organization standards",
            "{org?, server? (default: the organization the file in front was opened from)} → {org (null: none applies), docs: {url, label} or null, guidelines, library: {file, name, version, enabled (on in this file), id?, components?, styles?, collections?, variables? (each [{id, name, …}], at most 200)} or null, review, text (what an agent follows, in a paragraph)}: what agents always follow in an organization's files",
            false,
            standards
        ),
        spec!(
            "org.check",
            "Check against organization standards",
            "{ids: [layer ids] (and what they hold, at most 500 layers), org?, server?} → {org (null: no organization's standards apply), findings: [{rule: org.palette|org.radius|org.textStyle, severity, node, name, message}]}: raw colours off the organization's brand palette, corner radii off its scale and text with no text style; changes nothing",
            false,
            check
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
