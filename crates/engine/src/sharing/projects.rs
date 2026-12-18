//! Projects (step 3 of accounts): an organization's files, grouped ([`crate::orgs`]). A project
//! says what the organization's members may do with its files (edit, comment, view or nothing);
//! its owners and admins always edit, guests see no projects.
//!
//! `project.list`, `project.create`, `project.update`, `project.delete`, `project.files`,
//! `project.moveFile`, `project.open` (joins a project's file with the access you have there, or
//! opens its offline copy when the server can't be reached: [`crate::offline`]),
//! `project.newFile` (an empty file made on the server in a project, opened live) and
//! `project.moveOpenFile` (the open tab's file into a project: uploaded first when it is on this
//! computer),
//! each on the server in Preferences unless `server` names another.
//!
//! The organization files opened on this computer are remembered ([`RecentOrgFile`], Home ›
//! Recents): `project.recent` lists them, and with `refresh` asks their projects for their names
//! now. A file's name follows it wherever it is known: in the open file (renamed by anyone in it),
//! and in every project listing.

use figcraft_collab::message::{Access, Admin, AdminReply, FileInfo, NewLink, ProjectInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::offline::OrgFile;
use crate::params::{get, req_string, string};
use crate::{DocState, EngineError, Result, Session, bad, spec};

/// Most organization files remembered as recent: opening another drops the oldest.
pub const MAX_RECENT_ORG_FILES: usize = 30;

/// An organization file opened on this computer (Home › Recents).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentOrgFile {
    /// The server (as Preferences names it), the file's id there, and its organization and project
    /// (empty while unknown).
    pub server: String,
    pub file: String,
    pub org: String,
    pub project: String,
    /// Its name, as last seen (empty until known).
    pub name: String,
    /// When it was last opened here (seconds since 1970).
    pub opened: u64,
}

fn recent_json(r: &RecentOrgFile) -> Value {
    json!({"server": r.server, "file": r.file, "org": r.org, "project": r.project, "name": r.name, "opened": r.opened})
}

impl Session {
    /// Remember that `file` on `server` was opened now (first in the list).
    fn opened_org_file(&mut self, server: &str, file: &str, org: Option<&str>, project: Option<&str>, name: Option<&str>) {
        let list = &mut self.prefs.recent_org_files;
        let mut r = list.iter().position(|r| r.server == server && r.file == file).map(|i| list.remove(i)).unwrap_or_default();
        r.server = server.to_string();
        r.file = file.to_string();
        for (field, v) in [(&mut r.org, org), (&mut r.project, project), (&mut r.name, name)] {
            if let Some(v) = v.map(str::trim).filter(|v| !v.is_empty()) {
                *field = v.to_string();
            }
        }
        r.opened = crate::cmd::comment::now_secs();
        list.insert(0, r);
        list.truncate(MAX_RECENT_ORG_FILES);
        self.prefs_unsaved = true;
    }

    /// What a listing of `server` says about files: their names now, and the project they are in.
    fn seen_org_files(&mut self, server: &str, org: &str, project: &str, files: &[FileInfo]) {
        for r in self.prefs.recent_org_files.iter_mut().filter(|r| r.server == server) {
            let Some(f) = files.iter().find(|f| f.id == r.file) else { continue };
            let changed = r.name != f.name || r.org != org || r.project != project;
            if changed {
                r.name.clone_from(&f.name);
                r.org = org.to_string();
                r.project = project.to_string();
                self.prefs_unsaved = true;
            }
        }
    }

    /// The names of the organization files open in tabs, as their documents say now (renamed by
    /// you or by anyone else in the file): the recent files list says them too. The desktop app
    /// calls this every few seconds.
    pub fn note_org_file_names(&mut self) {
        let open: Vec<(String, String, String)> = self
            .live
            .iter()
            .filter_map(|l| {
                let f = l.org_file.as_ref()?;
                let ds = self.docs.iter().find(|d| Some(d.uid) == l.doc_uid)?;
                Some((f.server.clone(), f.file.clone(), ds.document_itself().name.clone()))
            })
            .collect();
        for (server, file, name) in open {
            let name = name.trim();
            if let Some(r) = self.prefs.recent_org_files.iter_mut().find(|r| r.server == server && r.file == file)
                && !name.is_empty()
                && r.name != name
            {
                r.name = name.to_string();
                self.prefs_unsaved = true;
            }
        }
    }
}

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
    let (server, reply) = as_me(s, CMD, p, Admin::ProjectFiles { org: org.clone(), project: project.clone() })?;
    match reply {
        AdminReply::Files(files) => {
            s.seen_org_files(&server, &org, &project, &files);
            Ok(json!({"server": server, "files": files.iter().map(file_json).collect::<Vec<_>>()}))
        }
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
fn join_org_file(s: &mut Session, cmd: &str, server: &str, file: &str, org: Option<&str>, name: Option<&str>, link: &NewLink) -> Result<Value> {
    let invite = format!("figcraft://join?server={server}&file={file}&token={}", link.token);
    let org_file = OrgFile { server: server.to_string(), file: file.to_string() };
    // Opened here before: its copy shows at once, and only what changed since comes over.
    if let Some(opened) = s.open_from_kept_copy(cmd, &org_file, &invite) {
        let mut out = opened?;
        if let (Some(org), Some(id)) = (org, out["session"].as_u64()) {
            s.org_design_pending.push((id, server.to_string(), org.to_string()));
        }
        out["access"] = json!(link.link.access.id());
        return Ok(out);
    }
    let id = crate::live::start_join(s, cmd, &invite, None, None, None)?;
    s.live.mark_org_file(id, org_file);
    // Its tab shows at once, standing in for the file until it arrives (read-only meanwhile).
    let stand_in = DocState::new(figcraft_doc::Document::new(name.unwrap_or("…")), None);
    let uid = stand_in.uid;
    s.active = s.docs.len();
    s.docs.push(stand_in);
    s.live.stand_in(id, uid);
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
    let org = string(p, "org").map(|o| o.trim().to_string()).filter(|o| !o.is_empty());
    open_file(s, CMD, &server, &file, org.as_deref(), string(p, "project").as_deref(), string(p, "name").as_deref())
}

/// Open `file` on `server` as your account there (a file link, [`crate::team::account_link`]):
/// as `project.open` does.
pub(crate) fn open_with_account(s: &mut Session, cmd: &str, server: &str, file: &str) -> Result<Value> {
    open_file(s, cmd, server, file, None, None, None)
}

/// Open organization or shared `file` on `server` for command `cmd`: the tab it is in already, else
/// your personal link to it, else the copy kept on this computer when the server can't be reached.
fn open_file(s: &mut Session, cmd: &str, server: &str, file: &str, org: Option<&str>, project: Option<&str>, name: Option<&str>) -> Result<Value> {
    let (server, file) = (server.to_string(), file.to_string());
    // Open already in a tab: that tab comes to the front, and nothing opens twice.
    if let Some(out) = bring_open_tab(s, &OrgFile { server: server.clone(), file: file.trim().to_string() }) {
        return Ok(out);
    }
    let token = s.account_access(cmd, &server)?;
    match crate::account::ask(s, &server, &token, Some(Admin::OpenProjectFile { file: file.clone() })) {
        Ok((_, Some(AdminReply::Link(link)))) => {
            // Its name for the tab standing in for it: as given, else as the recent files know it.
            let shown = name.filter(|n| !n.trim().is_empty()).map(str::to_string).or_else(|| {
                s.prefs.recent_org_files.iter().find(|r| r.server == server && r.file == file).map(|r| r.name.clone()).filter(|n| !n.is_empty())
            });
            let out = join_org_file(s, cmd, &server, &file, org, shown.as_deref(), &link)?;
            s.opened_org_file(&server, &file, org, project, name);
            Ok(out)
        }
        Ok((_, Some(AdminReply::Failed { reason }))) => Err(EngineError::Other(reason)),
        Ok((_, None)) => Err(EngineError::Other(format!("{server} didn't answer"))),
        Ok(_) => Err(bad(cmd, format!("{server} doesn't keep projects (update the server)"))),
        // Asked in the background: the answer is on its way, so the copy must not open meanwhile
        // (the live file opens when it arrives, in a tab of its own).
        Err(EngineError::Waiting) => Err(EngineError::Waiting),
        // The server couldn't be reached: the copy kept on this computer opens, if there is one.
        Err(e) => s.open_offline_copy(&OrgFile { server: server.clone(), file: file.clone() }, &e.to_string()).ok_or(e),
    }
}

/// The tab organization file `file` is open in, brought to the front: its session as `project.open`
/// gives it, with `alreadyOpen: true` and the tab's `document` index; `None` when it isn't open.
fn bring_open_tab(s: &mut Session, file: &OrgFile) -> Option<Value> {
    let (id, uid) = s.live.iter().find(|l| l.org_file.as_ref() == Some(file)).and_then(|l| Some((l.id, l.doc_uid?)))?;
    let index = s.docs.iter().position(|d| d.uid == uid)?;
    s.active = index;
    let mut out = s.live.get(id).map_or(Value::Null, |l| s.summary(l));
    out["alreadyOpen"] = json!(true);
    out["document"] = json!(index);
    Some(out)
}

/// Keep `snapshot` on the server as a new file of yours named `name`, and put it in `org`'s
/// `project`: the new file's id. If it can't go into the project it is removed again, so nothing is
/// left behind outside it.
fn put_in_project(
    s: &mut Session,
    cmd: &str,
    p: &Value,
    name: String,
    snapshot: Vec<figcraft_collab::Change>,
    org: String,
    project: String,
) -> Result<(String, String)> {
    let (server, reply) = as_me(s, cmd, p, Admin::Publish { name, snapshot })?;
    let file = match reply {
        AdminReply::Published { file, .. } | AdminReply::Hosted { file, .. } => file.id,
        _ => return Err(bad(cmd, format!("{server} didn't keep the new file"))),
    };
    let token = s.account_access(cmd, &server)?;
    let moved = crate::account::ask(s, &server, &token, Some(Admin::MoveFile { file: file.clone(), org, project }));
    let failed = match moved {
        Ok((_, Some(AdminReply::Failed { reason }))) => Some(reason),
        Ok((_, None)) => Some(format!("{server} didn't answer")),
        Err(e) => Some(e.to_string()),
        Ok(_) => None,
    };
    if let Some(reason) = failed {
        let _ = crate::account::ask(s, &server, &token, Some(Admin::Remove { file }));
        return Err(EngineError::Other(format!("the file couldn't go into the project: {reason}")));
    }
    Ok((server, file))
}

/// The snapshot a new server file starts from.
fn snapshot_of(doc: figcraft_doc::Document) -> Result<Vec<figcraft_collab::Change>> {
    figcraft_collab::Replica::new(doc).snapshot().map_err(|e| EngineError::Other(e.to_string()))
}

fn new_file(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.newFile";
    let (org, project) = (req_string(CMD, p, "org")?, req_string(CMD, p, "project")?);
    let name = string(p, "name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Untitled".to_string());
    let mut doc = figcraft_doc::Document::new(&name);
    doc.repair();
    let (server, file) = put_in_project(s, CMD, p, name, snapshot_of(doc)?, org, project.clone())?;
    let mut p = p.clone();
    p["file"] = json!(file);
    p["server"] = json!(server);
    let mut out = open(s, &p)?;
    out["file"] = json!(file);
    out["project"] = json!(project);
    Ok(out)
}

/// `project.moveOpenFile`: the file in the open tab goes into a project. One already on the server
/// (an organization file, or one you published there) just moves. A file on this computer is kept
/// on the server as yours, goes into the project, and opens live in place of its tab: from then on
/// it is an organization file. The file on disk stays as it was last saved.
fn move_open_file(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.moveOpenFile";
    let (org, project) = (req_string(CMD, p, "org")?, req_string(CMD, p, "project")?);
    let server = crate::account::server_param(CMD, s, p)?;
    let (uid, branch, path, doc) = s.ds().map(|d| (d.uid, d.branch_of.is_some(), d.path.clone(), d.doc.clone()))?;
    if branch {
        return Err(bad(CMD, "this tab shows a branch: move its main file instead"));
    }
    let live = s.live_of(uid);
    let (session, active) = (live.id, live.status.active() || live.disconnected());
    let on_server = live
        .org_file
        .as_ref()
        .filter(|f| f.server.trim() == server.trim())
        .map(|f| f.file.clone())
        .or_else(|| live.published.as_ref().filter(|pb| pb.server.trim() == server.trim()).map(|pb| pb.file.clone()));
    if let Some(file) = on_server {
        let (server, _) = as_me(s, CMD, p, Admin::MoveFile { file: file.clone(), org: org.clone(), project: project.clone() })?;
        // One you published is an organization file now: its offline copy is kept too.
        s.live.mark_org_file(session, OrgFile { server: server.clone(), file: file.clone() });
        s.doc_orgs.insert(uid, (server.clone(), org.clone()));
        return Ok(json!({"server": server, "file": file, "org": org, "project": project, "uploaded": false}));
    }
    if active {
        return Err(bad(
            CMD,
            "this file is in a live session that isn't yours on the organization's server: leave the session (collab.leave) to move your copy into a project",
        ));
    }
    let name = doc.name.clone();
    let (server, file) = put_in_project(s, CMD, p, name.clone(), snapshot_of((*doc).clone())?, org.clone(), project.clone())?;
    // The tab on this computer gives way to the file on the server (what it had unsaved is there).
    if let Some(i) = s.docs.iter().position(|d| d.uid == uid) {
        s.execute("file.close", &json!({"index": i, "force": true}))?;
    }
    let mut p = p.clone();
    p["file"] = json!(file);
    p["server"] = json!(server);
    let mut out = open(s, &p)?;
    out["file"] = json!(file);
    out["org"] = json!(org);
    out["project"] = json!(project);
    out["uploaded"] = json!(true);
    out["from"] = json!(path);
    Ok(out)
}

/// `project.recent`: the organization files opened here; with `refresh`, their projects are asked
/// for their names first (a project that can't be asked keeps the names last seen).
fn recent(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.recent";
    let server = crate::account::server_param(CMD, s, p)?;
    if crate::params::boolean(p, "refresh").unwrap_or(false) && s.signed_in(&server).is_some() {
        let mut asked: Vec<(String, String)> = Vec::new();
        for r in s.prefs.recent_org_files.iter().filter(|r| r.server == server && !r.org.is_empty() && !r.project.is_empty()) {
            if !asked.iter().any(|(o, pr)| *o == r.org && *pr == r.project) {
                asked.push((r.org.clone(), r.project.clone()));
            }
        }
        for (org, project) in asked {
            match files(s, &json!({"org": org, "project": project, "server": server})) {
                Ok(_) => {}
                // Waiting for the server's answer: the command runs again once it is in.
                Err(EngineError::Waiting) => return Err(EngineError::Waiting),
                Err(e) => log::info!("{CMD}: a project's files couldn't be listed: {e}"),
            }
        }
    }
    let list: Vec<Value> = s.prefs.recent_org_files.iter().filter(|r| r.server == server).map(recent_json).collect();
    Ok(json!({"server": server, "files": list}))
}

/// `project.forgetRecent`: drop a file from the organization files opened here (it stays on the
/// server).
fn forget_recent(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.forgetRecent";
    let file = req_string(CMD, p, "file")?;
    let server = crate::account::server_param(CMD, s, p)?;
    let before = s.prefs.recent_org_files.len();
    s.prefs.recent_org_files.retain(|r| !(r.server == server && r.file == file));
    let forgotten = s.prefs.recent_org_files.len() < before;
    if forgotten {
        s.prefs_unsaved = true;
    }
    Ok(json!({"forgotten": forgotten}))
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
            "{file, org? (the organization whose project holds it: once the file arrives it follows the organization's design system, as `org.applyDesignSystem`), project? (the project it is in), name? (its name; both for the recent files: `project.recent`), server?} → the new session (as `collab.join`) with access: edit|comment|view, what you may do there by your role, and offline: false. A file open already in a tab isn't opened again: its tab comes to the front (alreadyOpen: true, document: the tab's index). When the server can't be reached and this computer keeps an offline copy of the file, the copy opens instead, not connected: {session, offline: true, file, server, name, saved (when it was last in step with the server, seconds since 1970)}; `collab.reconnect` syncs it",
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
        spec!(
            "project.moveOpenFile",
            "Move to project…",
            "{org, project, server?} → {server, file, org, project, uploaded}: the file in the open tab goes into the project. An organization file, or one you published to the server, moves there (uploaded: false). A file on this computer is kept on the server as yours, goes into the project and opens live in place of its tab (uploaded: true, with the new session as `project.open` and from: the path on disk, which stays as it was last saved). The file's owner or the organization's admins",
            false,
            move_open_file
        ),
        spec!(
            "project.recent",
            "Recent organization files",
            "{refresh? (ask their projects for their names now), server?} → {server, files: [{server, file, org, project, name, opened}]}: the organization files opened on this computer, most recently opened first. Names follow renames: in an open file, and in every project listing",
            false,
            recent
        ),
        spec!(
            "project.forgetRecent",
            "Remove from recents",
            "{file, server?} → {forgotten}: drop a file from the organization files opened here; it stays on the server",
            false,
            forget_recent
        ),
    ]
}
