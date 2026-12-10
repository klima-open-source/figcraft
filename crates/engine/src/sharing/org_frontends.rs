//! An organization's frontends: the code bases its designs are implemented in. Each keeps its
//! stack, its repository, the skill an agent follows to implement a design there and its component
//! mappings (`figcraft.connect.json`). Its owners and admins keep them (`org.saveFrontend`,
//! `org.deleteFrontend`; Home ▸ Organization ▸ Frontends); its members use them: `org.useFrontend`
//! brings a frontend's mappings into the file in front and answers its skill, the in-app agent
//! lists each frontend of the file's organization as a skill (`org.frontendSkills`), and the MCP
//! prompt `implement_design` takes a `frontend`.
//!
//! A file's organization is the one it was opened from (`project.open` with `org`), or the one a
//! command names.

pub use figcraft_collab::message::MAX_FRONTENDS;
use figcraft_collab::message::{Admin, AdminReply, Frontend, OrgFrontends};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::orgs::as_me;
use crate::params::{get, req_string, string};
use crate::{Result, Session, bad, spec};

/// How many links a mappings text holds (0 when it holds none or isn't a connect file).
fn links(mappings: &str) -> usize {
    serde_json::from_str::<Value>(mappings).ok().and_then(|v| v["links"].as_array().map(Vec::len)).unwrap_or(0)
}

fn frontend_json(f: &Frontend) -> Value {
    json!({"frontend": f.id, "name": f.name, "stack": f.stack, "repo": f.repo, "skill": f.skill, "mappings": f.mappings, "links": links(&f.mappings)})
}

fn list_json(server: &str, d: &OrgFrontends) -> Value {
    json!({"server": server, "org": d.org, "editable": d.editable, "frontends": d.frontends.iter().map(frontend_json).collect::<Vec<_>>()})
}

fn answer(cmd: &str, (server, reply): (String, AdminReply)) -> Result<(String, OrgFrontends)> {
    match reply {
        AdminReply::Frontends(d) => Ok((server, *d)),
        _ => Err(bad(cmd, format!("{server} doesn't keep frontends (update the server)"))),
    }
}

/// The organization `p` names, else the active file's (the one it was opened from), with the
/// parameters to ask its server with.
fn org_of(s: &Session, cmd: &str, p: &Value) -> Result<(String, Value)> {
    let mut p = p.clone();
    if let Some(org) = string(&p, "org").filter(|o| !o.trim().is_empty()) {
        return Ok((org.trim().to_string(), p));
    }
    let uid = s.ds()?.uid;
    let (server, org) =
        s.doc_orgs.get(&uid).cloned().ok_or_else(|| bad(cmd, "this file wasn't opened from an organization's project: give `org`"))?;
    if string(&p, "server").is_none() {
        p["server"] = json!(server);
    }
    Ok((org, p))
}

fn fetch(s: &mut Session, cmd: &str, p: &Value) -> Result<(String, OrgFrontends)> {
    let (org, p) = org_of(s, cmd, p)?;
    answer(cmd, as_me(s, cmd, &p, Admin::Frontends { org })?)
}

fn frontends(s: &mut Session, p: &Value) -> Result<Value> {
    let (server, d) = fetch(s, "org.frontends", p)?;
    Ok(list_json(&server, &d))
}

/// The frontend `key` (its id or name) of `d`.
fn find<'a>(cmd: &str, d: &'a OrgFrontends, key: &str) -> Result<&'a Frontend> {
    let key = key.trim();
    d.frontends
        .iter()
        .find(|f| f.id == key || f.name.eq_ignore_ascii_case(key))
        .ok_or_else(|| bad(cmd, format!("the organization has no frontend `{key}` (org.frontends lists them)")))
}

fn save_frontend(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.saveFrontend";
    let org = req_string(CMD, p, "org")?;
    let mut f = match string(p, "frontend").filter(|k| !k.trim().is_empty()) {
        Some(key) => {
            let (_, d) = fetch(s, CMD, p)?;
            find(CMD, &d, &key)?.clone()
        }
        None => Frontend::default(),
    };
    for (key, field) in [("name", &mut f.name), ("stack", &mut f.stack), ("repo", &mut f.repo), ("skill", &mut f.skill)] {
        if let Some(v) = string(p, key) {
            *field = v;
        }
    }
    match (get(p, "mappings"), string(p, "mappingsPath")) {
        (Some(v @ Value::Object(_)), _) => f.mappings = serde_json::to_string_pretty(v).unwrap_or_default(),
        (Some(Value::String(t)), _) => f.mappings = t.clone(),
        (Some(Value::Null), _) => f.mappings.clear(),
        (Some(_), _) => return Err(bad(CMD, "`mappings` is a connect file (an object or JSON text), or null")),
        (None, Some(path)) => {
            let bytes = crate::cmd::file::read_capped(path.trim(), figcraft_collab::message::MAX_FRONTEND_MAPPINGS as u64)?;
            f.mappings = String::from_utf8(bytes).map_err(|_| bad(CMD, "the mappings file isn't text"))?;
        }
        (None, None) => {}
    }
    if f.name.trim().is_empty() {
        return Err(bad(CMD, "a frontend needs a `name`"));
    }
    answer(CMD, as_me(s, CMD, p, Admin::SaveFrontend { org, frontend: f })?).map(|(server, d)| list_json(&server, &d))
}

fn delete_frontend(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.deleteFrontend";
    let org = req_string(CMD, p, "org")?;
    let key = req_string(CMD, p, "frontend")?;
    let (_, d) = fetch(s, CMD, p)?;
    let id = find(CMD, &d, &key)?.id.clone();
    answer(CMD, as_me(s, CMD, p, Admin::DeleteFrontend { org, frontend: id })?).map(|(server, d)| list_json(&server, &d))
}

/// The instructions an agent follows to implement a design for `f`: what it is, then its skill.
pub fn skill_text(f: &Frontend) -> String {
    let mut out = format!("Implement the design for the frontend \"{}\"", f.name);
    if !f.stack.is_empty() {
        out.push_str(&format!(", built with {}", f.stack));
    }
    if !f.repo.is_empty() {
        out.push_str(&format!(", in the repository {}", f.repo));
    }
    out.push_str(".\n\n");
    if links(&f.mappings) > 0 {
        out.push_str("Its component mappings link the design's components to its code: run_command org.useFrontend {\"frontend\": \"");
        out.push_str(&f.name);
        out.push_str("\"} brings them into the open file first (one undo step), then layers with `code` use them.\n\n");
    }
    if f.skill.is_empty() {
        out.push_str("Its owners wrote no instructions of their own: follow the project's conventions.");
    } else {
        out.push_str(&f.skill);
    }
    out
}

fn use_frontend(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.useFrontend";
    let key = req_string(CMD, p, "frontend")?;
    s.doc()?;
    let (server, d) = fetch(s, CMD, p)?;
    let f = find(CMD, &d, &key)?.clone();
    let (linked, warnings) = if links(&f.mappings) > 0 {
        let r = s.execute("codeConnect.import", &json!({"json": f.mappings}))?;
        (r["linked"].clone(), r["warnings"].clone())
    } else {
        (json!(0), json!([]))
    };
    Ok(
        json!({"server": server, "org": d.org, "frontend": f.id, "name": f.name, "stack": f.stack, "repo": f.repo, "skill": skill_text(&f), "linked": linked, "warnings": warnings}),
    )
}

fn frontend_skills(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.frontendSkills";
    let (server, d) = fetch(s, CMD, p)?;
    let skills: Vec<Value> = d
        .frontends
        .iter()
        .map(|f| {
            let stack = if f.stack.is_empty() { String::new() } else { format!(" ({})", f.stack) };
            json!({"name": format!("Implement for {}", f.name), "description": format!("Implement the selected design in the {}{stack} frontend of the organization, its way", f.name), "body": skill_text(f)})
        })
        .collect();
    Ok(json!({"server": server, "org": d.org, "skills": skills}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "org.frontends",
            "Organization frontends",
            "{org? (default: the organization the file in front was opened from), server?} → {server, org, editable (owners and admins), frontends: [{frontend (its id), name, stack, repo, skill, mappings (connect JSON text), links}]}: the code bases the organization implements its designs in",
            false,
            frontends
        ),
        spec!(
            "org.saveFrontend",
            "Save frontend",
            "{org, frontend? (its id or name: change it; missing: a new one), name, stack?, repo? (https://, ssh:// or git@), skill? (Markdown: how to implement a design there), mappings? (a connect file as codeConnect.export writes it: object or JSON text; null: none) | mappingsPath? (a figcraft.connect.json), server?} → as org.frontends. Owners and admins; at most 16",
            false,
            save_frontend
        ),
        spec!(
            "org.deleteFrontend",
            "Delete frontend",
            "{org, frontend (its id or name), server?} → as org.frontends. Owners and admins",
            false,
            delete_frontend
        ),
        spec!(
            "org.useFrontend",
            "Use frontend",
            "{frontend (its id or name), org? (default: the file's), server?} → {server, org, frontend, name, stack, repo, skill (the instructions to follow), linked, warnings}: brings the frontend's component mappings into the file in front (codeConnect.import, one undo step) and answers its skill",
            false,
            use_frontend
        ),
        spec!(
            "org.frontendSkills",
            "Frontend skills",
            "{org? (default: the file's), server?} → {server, org, skills: [{name (\"Implement for <frontend>\"), description, body}]}: the organization's frontends as skills for an agent",
            false,
            frontend_skills
        ),
    ]
}

impl Session {
    /// The organization the active file was opened from, and its server.
    pub fn doc_org(&self) -> Option<(String, String)> {
        let uid = self.ds().ok()?.uid;
        self.doc_orgs.get(&uid).cloned()
    }
}
