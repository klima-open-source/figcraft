//! Projects (step 3 of accounts): an organization's files, grouped ([`crate::orgs`]). A project
//! says what the organization's members may do with its files (edit, comment, view or nothing);
//! its owners and admins always edit, guests see no projects.
//!
//! `project.list`, `project.create`, `project.update`, `project.delete`, `project.files`,
//! `project.moveFile`, `project.open` (joins a project's file with the access you have there, or
//! opens its offline copy when the server can't be reached: [`crate::offline`]) and
//! `project.newFile` (an empty file made on the server in a project, opened live),
//! each on the server in Preferences unless `server` names another.

use figcraft_collab::message::{Access, Admin, AdminReply, FileInfo, NewLink, ProjectInfo};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::offline::OrgFile;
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

/// Join file `file` on `server` with the link the server gave for it, marked as an organization
/// file so its offline copy is kept ([`crate::offline`]).
fn join_org_file(s: &mut Session, cmd: &str, server: &str, file: &str, org: Option<&str>, link: &NewLink) -> Result<Value> {
    let invite = format!("figcraft://join?server={server}&file={file}&token={}", link.token);
    let id = crate::live::start_join(s, cmd, &invite, None, None, None)?;
    s.live.mark_org_file(id, OrgFile { server: server.to_string(), file: file.to_string() });
    // Once it arrives, it follows its organization's design system.
    if let Some(org) = org {
        s.org_design_pending.push((id, server.to_string(), org.to_string()));
    }
    let mut out = s.live.get(id).map_or(Value::Null, |l| s.summary(l));
    out["access"] = json!(link.link.access.id());
    out["offline"] = json!(false);
    Ok(out)
}

fn open(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.open";
    let file = req_string(CMD, p, "file")?;
    let server = crate::account::server_param(CMD, s, p)?;
    let token = s.account_access(CMD, &server)?;
    match crate::account::ask(s, &server, &token, Some(Admin::OpenProjectFile { file: file.clone() })) {
        Ok((_, Some(AdminReply::Link(link)))) => {
            let org = string(p, "org").map(|o| o.trim().to_string()).filter(|o| !o.is_empty());
            join_org_file(s, CMD, &server, &file, org.as_deref(), &link)
        }
        Ok((_, Some(AdminReply::Failed { reason }))) => Err(EngineError::Other(reason)),
        Ok((_, None)) => Err(EngineError::Other(format!("{server} didn't answer"))),
        Ok(_) => Err(bad(CMD, format!("{server} doesn't keep projects (update the server)"))),
        // The server couldn't be reached: the copy kept on this computer opens, if there is one.
        Err(e) => s.open_offline_copy(&OrgFile { server: server.clone(), file: file.clone() }, &e.to_string()).ok_or(e),
    }
}

fn new_file(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.newFile";
    let (org, project) = (req_string(CMD, p, "org")?, req_string(CMD, p, "project")?);
    let name = string(p, "name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Untitled".to_string());
    let mut doc = figcraft_doc::Document::new(&name);
    doc.repair();
    let snapshot = figcraft_collab::Replica::new(doc).snapshot().map_err(|e| EngineError::Other(e.to_string()))?;
    let (server, reply) = as_me(s, CMD, p, Admin::Publish { name, snapshot })?;
    let file = match reply {
        AdminReply::Published { file, .. } | AdminReply::Hosted { file, .. } => file.id,
        _ => return Err(bad(CMD, format!("{server} didn't keep the new file"))),
    };
    let token = s.account_access(CMD, &server)?;
    let moved = crate::account::ask(s, &server, &token, Some(Admin::MoveFile { file: file.clone(), org, project: project.clone() }));
    let failed = match moved {
        Ok((_, Some(AdminReply::Failed { reason }))) => Some(reason),
        Ok((_, None)) => Some(format!("{server} didn't answer")),
        Err(e) => Some(e.to_string()),
        Ok(_) => None,
    };
    if let Some(reason) = failed {
        // Not left behind outside the project: the new file is empty.
        let _ = crate::account::ask(s, &server, &token, Some(Admin::Remove { file }));
        return Err(EngineError::Other(format!("the new file couldn't go into the project: {reason}")));
    }
    let mut p = p.clone();
    p["file"] = json!(file);
    p["server"] = json!(server);
    let mut out = open(s, &p)?;
    out["file"] = json!(file);
    out["project"] = json!(project);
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
            "{file, org? (the organization whose project holds it: once the file arrives it follows the organization's design system, as `org.applyDesignSystem`), server?} → the new session (as `collab.join`) with access: edit|comment|view, what you may do there by your role, and offline: false. When the server can't be reached and this computer keeps an offline copy of the file, the copy opens instead, not connected: {session, offline: true, file, server, name, saved (when it was last in step with the server, seconds since 1970)}; `collab.reconnect` syncs it",
            false,
            open
        ),
        spec!(
            "project.newFile",
            "New file in project",
            "{org, project, name? (default Untitled), server?} → the new file's session (as `project.open`) with file and project: an empty file made on the server in the project and opened live. Members who may add files to the project",
            false,
            new_file
        ),
    ]
}
