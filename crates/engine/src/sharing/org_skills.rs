//! An organization's skills: instructions its members' agents follow (how to implement a design in
//! one of its frontends, its writing rules…), uploaded as `.skill` packages (a zip with a
//! `SKILL.md` and the files it refers to) or a lone `SKILL.md`. Its owners and admins upload and
//! remove them (`org.uploadSkill`, `org.deleteSkill`; Home ▸ Organization ▸ Skills); its members
//! use them: the in-app agent lists the skills of the file's organization (`org.skillBook`) and
//! reads their files (`org.skillFile`), `org.useSkill` brings a skill's component mappings into
//! the file in front, and the MCP prompt `implement_design` takes a `skill`.
//!
//! A file's organization is the one it was opened from (`project.open` with `org`), or the one a
//! command names.

use base64::Engine as _;
use figcraft_collab::message::{Admin, AdminReply, OrgSkills, SkillInfo, SkillPackage};
pub use figcraft_collab::message::{MAX_ORG_SKILLS, MAX_SKILL_UPLOAD};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::orgs::as_me;
use crate::params::{req_string, string};
use crate::{Result, Session, bad, spec};

/// How many links a mappings text holds (0 when it holds none or isn't a connect file).
fn links(mappings: &str) -> usize {
    serde_json::from_str::<Value>(mappings).ok().and_then(|v| v["links"].as_array().map(Vec::len)).unwrap_or(0)
}

fn info_json(k: &SkillInfo) -> Value {
    json!({"skill": k.id, "name": k.name, "description": k.description, "files": k.files, "mappings": k.mappings, "skipped": k.skipped, "by": k.by, "uploaded": k.uploaded})
}

fn list_json(server: &str, d: &OrgSkills) -> Value {
    json!({"server": server, "org": d.org, "editable": d.editable, "skills": d.skills.iter().map(info_json).collect::<Vec<_>>()})
}

fn list(cmd: &str, (server, reply): (String, AdminReply)) -> Result<(String, OrgSkills)> {
    match reply {
        AdminReply::OrgSkills(d) => Ok((server, *d)),
        _ => Err(bad(cmd, format!("{server} doesn't keep skills (update the server)"))),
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

fn fetch(s: &mut Session, cmd: &str, p: &Value) -> Result<(String, OrgSkills)> {
    let (org, p) = org_of(s, cmd, p)?;
    list(cmd, as_me(s, cmd, &p, Admin::OrgSkills { org })?)
}

/// The skill `skill` names, with every file it carries.
fn package(s: &mut Session, cmd: &str, p: &Value) -> Result<(String, SkillPackage)> {
    let skill = req_string(cmd, p, "skill")?;
    let (org, p) = org_of(s, cmd, p)?;
    match as_me(s, cmd, &p, Admin::OrgSkill { org, skill })? {
        (server, AdminReply::OrgSkill(k)) => Ok((server, *k)),
        (server, _) => Err(bad(cmd, format!("{server} doesn't keep skills (update the server)"))),
    }
}

fn skills(s: &mut Session, p: &Value) -> Result<Value> {
    let (server, d) = fetch(s, "org.skills", p)?;
    Ok(list_json(&server, &d))
}

fn skill(s: &mut Session, p: &Value) -> Result<Value> {
    let (server, k) = package(s, "org.skill", p)?;
    let mut out = info_json(&k.info);
    out["server"] = json!(server);
    out["org"] = json!(k.org);
    out["instructions"] = json!(k.info.instructions);
    out["files"] = json!(k.files.iter().map(|f| json!({"path": f.path, "bytes": f.text.len()})).collect::<Vec<_>>());
    out["links"] = json!(links(&k.mappings));
    Ok(out)
}

fn skill_file(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.skillFile";
    let path = req_string(CMD, p, "path")?;
    let (_, k) = package(s, CMD, p)?;
    let f = k.files.iter().find(|f| f.path == path.trim()).ok_or_else(|| {
        let have = k.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>().join(", ");
        bad(CMD, format!("the skill {} has no file `{path}` (it has: {have})", k.info.name))
    })?;
    Ok(json!({"skill": k.info.id, "name": k.info.name, "path": f.path, "text": f.text}))
}

fn upload(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.uploadSkill";
    let path = req_string(CMD, p, "path")?;
    let bytes = crate::cmd::file::read_capped(path.trim(), MAX_SKILL_UPLOAD as u64)?;
    // Read here too, so a package that isn't a skill says why before it travels.
    figcraft_format::skill::read(&bytes).map_err(|e| bad(CMD, e))?;
    let file = std::path::Path::new(path.trim()).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let (org, p) = org_of(s, CMD, p)?;
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    list(CMD, as_me(s, CMD, &p, Admin::UploadSkill { org, file, data })?).map(|(server, d)| list_json(&server, &d))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.deleteSkill";
    let skill = req_string(CMD, p, "skill")?;
    let (org, p) = org_of(s, CMD, p)?;
    list(CMD, as_me(s, CMD, &p, Admin::DeleteSkill { org, skill })?).map(|(server, d)| list_json(&server, &d))
}

/// What an agent reads for `k`: its instructions, then how to reach its other files and mappings.
pub fn skill_text(k: &SkillInfo) -> String {
    let mut out = k.instructions.clone();
    if out.trim().is_empty() {
        out = k.description.clone();
    }
    if !k.files.is_empty() {
        out.push_str(&format!(
            "\n\nThe skill \"{}\" carries these files; read one with run_command org.skillFile {{\"skill\": \"{}\", \"path\": \"<path>\"}}:\n",
            k.name, k.name
        ));
        for f in &k.files {
            out.push_str(&format!("- {f}\n"));
        }
    }
    if k.mappings {
        out.push_str(&format!(
            "\n\nIts component mappings link the design's components to code: run_command org.useSkill {{\"skill\": \"{}\"}} brings them into the open file (one undo step), then layers with `code` use them.",
            k.name
        ));
    }
    out
}

fn use_skill(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.useSkill";
    s.doc()?;
    let (server, k) = package(s, CMD, p)?;
    let (linked, warnings) = if links(&k.mappings) > 0 {
        let r = s.execute("codeConnect.import", &json!({"json": k.mappings}))?;
        (r["linked"].clone(), r["warnings"].clone())
    } else {
        (json!(0), json!([]))
    };
    Ok(
        json!({"server": server, "org": k.org, "skill": k.info.id, "name": k.info.name, "text": skill_text(&k.info), "linked": linked, "warnings": warnings}),
    )
}

fn skill_book(s: &mut Session, p: &Value) -> Result<Value> {
    let (server, d) = fetch(s, "org.skillBook", p)?;
    let skills: Vec<Value> = d.skills.iter().map(|k| json!({"name": k.name, "description": k.description, "body": skill_text(k)})).collect();
    Ok(json!({"server": server, "org": d.org, "skills": skills}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "org.skills",
            "Organization skills",
            "{org? (default: the organization the file in front was opened from), server?} → {server, org, editable (owners and admins), skills: [{skill (its id), name, description, files (paths), mappings (it carries component mappings), skipped (files left out: not text), by, uploaded}]}: the instructions the organization's agents follow",
            false,
            skills
        ),
        spec!(
            "org.skill",
            "Organization skill",
            "{skill (its id or name), org?, server?} → {skill, name, description, instructions (its SKILL.md, Markdown), files: [{path, bytes}], mappings, links, skipped, by, uploaded}",
            false,
            skill
        ),
        spec!(
            "org.skillFile",
            "Skill file",
            "{skill (its id or name), path (as org.skill lists it), org?, server?} → {skill, name, path, text}: a file the skill carries",
            false,
            skill_file
        ),
        spec!(
            "org.uploadSkill",
            "Upload skill",
            "{path (a .skill package: a zip with a SKILL.md at its root or in its one folder, or a SKILL.md), org? (default: the file's), server?} → as org.skills. Owners and admins; one of the same name is replaced; at most 32, each at most 2 MiB",
            false,
            upload
        ),
        spec!("org.deleteSkill", "Delete skill", "{skill (its id or name), org?, server?} → as org.skills. Owners and admins", false, delete),
        spec!(
            "org.useSkill",
            "Use skill",
            "{skill (its id or name), org? (default: the file's), server?} → {server, org, skill, name, text (the instructions to follow), linked, warnings}: brings the skill's component mappings into the file in front (codeConnect.import, one undo step) and answers its instructions",
            false,
            use_skill
        ),
        spec!(
            "org.skillBook",
            "Skills for agents",
            "{org? (default: the file's), server?} → {server, org, skills: [{name, description, body}]}: the organization's skills as an agent loads them",
            false,
            skill_book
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
