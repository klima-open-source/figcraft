//! Sharing a file with people (step 4 of accounts): on a server you are signed in to, a file you
//! own (or edit) is shared with email addresses, each able to edit, comment or view, and can be
//! opened by everyone signed in to the server (general access). Each person opens it with a link
//! of their own for the most they may do; when that changes they are disconnected at once.
//!
//! `sharing.info`, `sharing.add`, `sharing.remove`, `sharing.general`, `sharing.open` and
//! `sharing.withMe`, each on the server in Preferences unless `server` names another.

use figcraft_collab::message::{Access, Admin, AdminReply, FileInfo, FileSharing};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::params::{req_string, string};
use crate::{EngineError, Result, Session, bad, spec};

fn access_name(a: Option<Access>) -> &'static str {
    a.map_or("none", Access::id)
}

fn sharing_json(server: &str, s: &FileSharing) -> Value {
    json!({
        "server": server, "file": s.file, "name": s.name, "owner": s.owner, "general": access_name(s.general),
        "yours": access_name(s.yours), "canShare": s.can_share,
        "people": s.people.iter().map(|p| json!({"email": p.email, "group": if p.group.is_empty() { Value::Null } else { json!(p.group) }, "name": p.name, "access": p.access.id(), "pending": p.pending, "added": p.added})).collect::<Vec<_>>(),
    })
}

fn file_json(f: &FileInfo) -> Value {
    json!({"file": f.id, "name": f.name, "created": f.created, "updated": f.updated, "people": f.people, "bytes": f.bytes})
}

fn as_me(s: &mut Session, cmd: &str, p: &Value, req: Admin) -> Result<(String, AdminReply)> {
    let server = crate::account::server_param(cmd, s, p)?;
    let token = s.account_access(cmd, &server)?;
    match crate::account::ask(s, &server, &token, Some(req))?.1 {
        Some(AdminReply::Failed { reason }) => Err(EngineError::Other(reason)),
        Some(reply) => Ok((server, reply)),
        None => Err(EngineError::Other(format!("{server} didn't answer"))),
    }
}

fn answer(cmd: &str, server: &str, reply: AdminReply) -> Result<Value> {
    match reply {
        AdminReply::Sharing(s) => Ok(sharing_json(server, &s)),
        _ => Err(bad(cmd, format!("{server} doesn't share files with people (update the server)"))),
    }
}

/// `access` for `cmd`: edit, comment or view (`none` too when `none_ok`: `Ok(None)`).
fn access_param(cmd: &str, p: &Value, none_ok: bool) -> Result<Option<Access>> {
    let a = req_string(cmd, p, "access")?;
    match a.trim() {
        "none" if none_ok => Ok(None),
        other => Access::parse(other)
            .map(Some)
            .ok_or_else(|| bad(cmd, if none_ok { "`access` is edit, comment, view or none" } else { "`access` is edit, comment or view" })),
    }
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.info";
    let file = req_string(CMD, p, "file")?;
    let (server, reply) = as_me(s, CMD, p, Admin::FileSharing { file })?;
    answer(CMD, &server, reply)
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.add";
    let (file, email) = (req_string(CMD, p, "file")?, req_string(CMD, p, "email")?);
    let access = if string(p, "access").is_none() { Some(Access::Edit) } else { access_param(CMD, p, false)? };
    let (server, reply) = as_me(s, CMD, p, Admin::ShareWith { file, email, access })?;
    answer(CMD, &server, reply)
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.remove";
    let (file, email) = (req_string(CMD, p, "file")?, req_string(CMD, p, "email")?);
    let (server, reply) = as_me(s, CMD, p, Admin::ShareWith { file, email, access: None })?;
    answer(CMD, &server, reply)
}

fn general(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.general";
    let file = req_string(CMD, p, "file")?;
    let access = access_param(CMD, p, true)?;
    let (server, reply) = as_me(s, CMD, p, Admin::SetGeneralAccess { file, access })?;
    answer(CMD, &server, reply)
}

fn open(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.open";
    let file = req_string(CMD, p, "file")?;
    let (server, reply) = as_me(s, CMD, p, Admin::OpenFile { file: file.clone() })?;
    let AdminReply::Link(link) = reply else { return Err(bad(CMD, format!("{server} doesn't share files with people (update the server)"))) };
    let invite = format!("figcraft://join?server={server}&file={file}&token={}", link.token);
    let id = crate::live::start_join(s, CMD, &invite, None, None, None)?;
    let mut out = s.live.get(id).map_or(Value::Null, |l| s.summary(l));
    out["access"] = json!(link.link.access.id());
    Ok(out)
}

fn transfer(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.transfer";
    let (file, email) = (req_string(CMD, p, "file")?, req_string(CMD, p, "email")?);
    let (server, _) = as_me(s, CMD, p, Admin::TransferFile { file: file.clone(), email: email.clone() })?;
    Ok(json!({"server": server, "file": file, "owner": email.trim().to_lowercase()}))
}

/// `group` as `org/id` (from `sharing.info`'s `group`, or `org` and `group` apart).
fn group_param(cmd: &str, p: &Value) -> Result<(String, String)> {
    let group = req_string(cmd, p, "group")?;
    match (string(p, "org"), group.split_once('/')) {
        (Some(org), _) => Ok((org, group)),
        (None, Some((org, id))) => Ok((org.to_string(), id.to_string())),
        (None, None) => Err(bad(cmd, "give `org` and `group`, or `group` as org/id (sharing.info lists it so)")),
    }
}

fn add_group(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.addGroup";
    let file = req_string(CMD, p, "file")?;
    let (org, group) = group_param(CMD, p)?;
    let access = if string(p, "access").is_none() { Some(Access::Edit) } else { access_param(CMD, p, false)? };
    let (server, reply) = as_me(s, CMD, p, Admin::ShareWithGroup { file, org, group, access })?;
    answer(CMD, &server, reply)
}

fn remove_group(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.removeGroup";
    let file = req_string(CMD, p, "file")?;
    let (org, group) = group_param(CMD, p)?;
    let (server, reply) = as_me(s, CMD, p, Admin::ShareWithGroup { file, org, group, access: None })?;
    answer(CMD, &server, reply)
}

fn with_me(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.withMe";
    let (server, reply) = as_me(s, CMD, p, Admin::SharedWithMe)?;
    match reply {
        AdminReply::Files(files) => Ok(json!({"server": server, "files": files.iter().map(file_json).collect::<Vec<_>>()})),
        _ => Err(bad(CMD, format!("{server} doesn't share files with people (update the server)"))),
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "sharing.info",
            "Who has access",
            "{file, server?} → {server, file, name, owner (email), general (what anyone signed in may do: edit|comment|view|none), yours, canShare, people: [{email, name, access, pending (hasn't opened it yet), added}]}",
            false,
            info
        ),
        spec!(
            "sharing.link",
            "Copy link",
            "{file, server?} → {link (figcraft://join?server=…&file=…&account=1: opens the file as the account of whoever follows it, for what they may do with it; no secret in it), url (the server's browser build with the link in the address's fragment, where the page offers the app; null when the server names none), why (when url is null)}",
            false,
            crate::team::file_link
        ),
        spec!(
            "sharing.add",
            "Share with someone",
            "{file, email, access? (edit|comment|view; default edit), server?} → as sharing.info: the file's owner and editors; lowering someone's access disconnects them",
            false,
            add
        ),
        spec!(
            "sharing.remove",
            "Stop sharing with someone",
            "{file, email, server?} → as sharing.info: they are disconnected at once",
            false,
            remove
        ),
        spec!(
            "sharing.general",
            "General access",
            "{file, access (edit|comment|view: anyone signed in to the server; none: restricted), server?} → as sharing.info: the file's owner and editors",
            false,
            general
        ),
        spec!(
            "sharing.open",
            "Open shared file",
            "{file, server?} → the new session (as `collab.join`) with access: edit|comment|view, the most you may do with the file (owner, shared with you, its project, general access)",
            false,
            open
        ),
        spec!(
            "sharing.transfer",
            "Transfer ownership",
            "{file, email, server?} → {server, file, owner}: gives the file to the account signed in with that address (it must have signed in to the server before). Its owner only; they keep editing it",
            false,
            transfer
        ),
        spec!(
            "sharing.addGroup",
            "Share with a group",
            "{file, group (org/id, or with org), org?, access? (edit|comment|view; default edit), server?} → as sharing.info: everyone in the organization's group gets that access while they are in it",
            false,
            add_group
        ),
        spec!("sharing.removeGroup", "Stop sharing with a group", "{file, group, org?, server?} → as sharing.info", false, remove_group),
        spec!(
            "sharing.withMe",
            "Shared with you",
            "{server?} → {server, files: [{file, name, created, updated, people, bytes}]}: the files others shared with you, most recently changed first",
            false,
            with_me
        ),
    ]
}
