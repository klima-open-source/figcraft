//! Projects (step 3 of accounts): an organization's files, grouped ([`crate::orgs`]). A project
//! says what the organization's members may do with its files (edit, comment, view or nothing);
//! its owners and admins always edit, guests see no projects.
//!
//! `project.list`, `project.create`, `project.update`, `project.delete`, `project.files`,
//! `project.moveFile` and `project.open` (joins a project's file with the access you have there),
//! each on the server in Preferences unless `server` names another.

use figcraft_collab::message::{Access, Admin, AdminReply, FileInfo, ProjectInfo};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::params::{get, req_string, string};
use crate::{EngineError, Result, Session, bad, spec};

fn access_name(a: Option<Access>) -> &'static str {
    a.map_or("none", Access::id)
}

fn project_json(p: &ProjectInfo) -> Value {
    json!({"project": p.id, "org": p.org, "name": p.name, "access": access_name(p.access), "yours": access_name(p.yours), "files": p.files, "created": p.created})
}

fn file_json(f: &FileInfo) -> Value {
    json!({"file": f.id, "name": f.name, "created": f.created, "updated": f.updated, "people": f.people, "bytes": f.bytes})
}

/// The `access` parameter: `Some(None)` for "none", `None` when it isn't given.
fn access_param(cmd: &str, p: &Value) -> Result<Option<Option<Access>>> {
    match string(p, "access").as_deref().map(str::trim) {
        None => Ok(None),
        Some("none") => Ok(Some(None)),
        Some(a) => Access::parse(a).map(|a| Some(Some(a))).ok_or_else(|| bad(cmd, "`access` is edit, comment, view or none")),
    }
}

/// Send `req` as you on the server `p` names (or the one in Preferences).
fn as_me(s: &mut Session, cmd: &str, p: &Value, req: Admin) -> Result<(String, AdminReply)> {
    let server = crate::account::server_param(cmd, s, p)?;
    let token = s.account_access(cmd, &server)?;
    match crate::account::ask(s, &server, &token, Some(req))?.1 {
        Some(AdminReply::Failed { reason }) => Err(EngineError::Other(reason)),
        Some(reply) => Ok((server, reply)),
        None => Err(EngineError::Other(format!("{server} didn't answer"))),
    }
}

fn projects(cmd: &str, server: &str, reply: AdminReply) -> Result<Value> {
    match reply {
        AdminReply::Projects(list) => Ok(json!({"server": server, "projects": list.iter().map(project_json).collect::<Vec<_>>()})),
        _ => Err(bad(cmd, format!("{server} doesn't keep projects (update the server)"))),
    }
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.list";
    let org = req_string(CMD, p, "org")?;
    let (server, reply) = as_me(s, CMD, p, Admin::Projects { org })?;
    projects(CMD, &server, reply)
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.create";
    let (org, name) = (req_string(CMD, p, "org")?, req_string(CMD, p, "name")?);
    let access = access_param(CMD, p)?.unwrap_or(Some(Access::Edit));
    let (server, reply) = as_me(s, CMD, p, Admin::CreateProject { org, name, access })?;
    projects(CMD, &server, reply)
}

fn update(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.update";
    let (org, project) = (req_string(CMD, p, "org")?, req_string(CMD, p, "project")?);
    let (name, access) = (string(p, "name"), access_param(CMD, p)?);
    if name.is_none() && access.is_none() {
        return Err(bad(CMD, "give a new `name`, a new `access`, or both"));
    }
    let (server, reply) = as_me(s, CMD, p, Admin::UpdateProject { org, project, name, access })?;
    projects(CMD, &server, reply)
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.delete";
    let (org, project) = (req_string(CMD, p, "org")?, req_string(CMD, p, "project")?);
    let (server, reply) = as_me(s, CMD, p, Admin::DeleteProject { org, project })?;
    projects(CMD, &server, reply)
}

fn files(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.files";
    let (org, project) = (req_string(CMD, p, "org")?, req_string(CMD, p, "project")?);
    let (server, reply) = as_me(s, CMD, p, Admin::ProjectFiles { org, project })?;
    match reply {
        AdminReply::Files(files) => Ok(json!({"server": server, "files": files.iter().map(file_json).collect::<Vec<_>>()})),
        _ => Err(bad(CMD, format!("{server} doesn't keep projects (update the server)"))),
    }
}

fn move_file(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.moveFile";
    let file = req_string(CMD, p, "file")?;
    let (org, project) = match get(p, "project") {
        Some(Value::Null) | None => (String::new(), String::new()),
        Some(_) => (req_string(CMD, p, "org")?, req_string(CMD, p, "project")?),
    };
    let (server, _) = as_me(s, CMD, p, Admin::MoveFile { file: file.clone(), org, project: project.clone() })?;
    Ok(json!({"server": server, "file": file, "project": if project.is_empty() { Value::Null } else { json!(project) }}))
}

fn open(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.open";
    let file = req_string(CMD, p, "file")?;
    let (server, reply) = as_me(s, CMD, p, Admin::OpenProjectFile { file: file.clone() })?;
    let AdminReply::Link(link) = reply else { return Err(bad(CMD, format!("{server} doesn't keep projects (update the server)"))) };
    let invite = format!("figcraft://join?server={server}&file={file}&token={}", link.token);
    let id = crate::live::start_join(s, CMD, &invite, None, None, None)?;
    // Once it arrives, it follows its organization's design system.
    if let Some(org) = string(p, "org").filter(|o| !o.trim().is_empty()) {
        s.org_design_pending.push((id, server.clone(), org.trim().to_string()));
    }
    let mut out = s.live.get(id).map_or(Value::Null, |l| s.summary(l));
    out["access"] = json!(link.link.access.id());
    Ok(out)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "project.list",
            "Projects",
            "{org, server?} → {server, projects: [{project, org, name, access (what members may do: edit|comment|view|none), yours (what you may do), files, created}]}: the organization's projects (none for guests)",
            false,
            list
        ),
        spec!(
            "project.create",
            "New project",
            "{org, name, access? (edit|comment|view|none: what the organization's members may do with its files; default edit), server?} → the projects. Not guests; owners and admins always edit",
            false,
            create
        ),
        spec!(
            "project.update",
            "Change project",
            "{org, project, name?, access?, server?} → the projects. The organization's owners and admins, or whoever made it; a new access disconnects whoever opened its files with the old one",
            false,
            update
        ),
        spec!("project.delete", "Delete project", "{org, project, server?} → the projects. Its files leave it and stay their owners'", false, delete),
        spec!(
            "project.files",
            "Project files",
            "{org, project, server?} → {server, files: [{file, name, created, updated, people, bytes}]}, most recently changed first",
            false,
            files
        ),
        spec!(
            "project.moveFile",
            "Move file to project",
            "{file, org?, project? (null or missing: out of its project), server?} → {server, file, project}: the file's owner (a member of the organization) or the organization's admins",
            false,
            move_file
        ),
        spec!(
            "project.open",
            "Open project file",
            "{file, org? (the organization whose project holds it: once the file arrives it follows the organization's design system, as `org.applyDesignSystem`), server?} → the new session (as `collab.join`) with access: edit|comment|view, what you may do there by your role",
            false,
            open
        ),
    ]
}
