//! Organizations (milestone M9, step 2 of accounts): on a server you are signed in to
//! ([`crate::account`]), you make organizations and invite people by email address with a role:
//! owner, admin, member or guest. Owners do everything; admins invite, remove and change roles
//! (not an owner's, and they don't make owners); members and guests see who is in it. Someone
//! invited is in the organization the first time they sign in with that address.
//!
//! `org.list`, `org.create`, `org.info`, `org.rename`, `org.invite`, `org.setRole`, `org.remove`,
//! `org.leave` and `org.delete`, each on the server in Preferences unless `server` names another.

pub use figcraft_collab::message::Role;
use figcraft_collab::message::{Admin, AdminReply, GroupInfo, OrgDetail, OrgInfo, OrgMember};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::params::{req_string, string};
use crate::{EngineError, Result, Session, bad, spec};

fn role_json(r: Role) -> &'static str {
    r.id()
}

fn info_json(o: &OrgInfo) -> Value {
    json!({"org": o.id, "name": o.name, "role": role_json(o.role), "members": o.members, "created": o.created})
}

fn member_json(m: &OrgMember) -> Value {
    json!({"id": m.id, "email": m.email, "name": m.name, "role": role_json(m.role), "pending": m.pending, "added": m.added})
}

fn detail_json(server: &str, d: &OrgDetail) -> Value {
    let mut v = info_json(&d.info);
    v["server"] = json!(server);
    v["people"] = json!(d.members.iter().map(member_json).collect::<Vec<_>>());
    v
}

/// The `role` parameter of `cmd` (`default` when missing).
fn role_param(cmd: &str, p: &Value, default: Option<Role>) -> Result<Role> {
    match string(p, "role") {
        None => default.ok_or_else(|| bad(cmd, "`role` is owner, admin, member or guest")),
        Some(r) => Role::parse(r.trim()).ok_or_else(|| bad(cmd, "`role` is owner, admin, member or guest")),
    }
}

/// Send `req` as you on the server `p` names (or the one in Preferences): the server and its answer.
pub(crate) fn as_me(s: &mut Session, cmd: &str, p: &Value, req: Admin) -> Result<(String, AdminReply)> {
    let server = crate::account::server_param(cmd, s, p)?;
    let token = s.account_access(cmd, &server)?;
    match crate::account::ask(s, &server, &token, Some(req))?.1 {
        Some(AdminReply::Failed { reason }) => Err(EngineError::Other(reason)),
        Some(reply) => Ok((server, reply)),
        None => Err(EngineError::Other(format!("{server} didn't answer"))),
    }
}

/// An answer that should be one organization's details.
fn detail(cmd: &str, server: &str, reply: AdminReply) -> Result<Value> {
    match reply {
        AdminReply::Org(d) => Ok(detail_json(server, &d)),
        AdminReply::Done => Ok(json!({"server": server, "done": true})),
        _ => Err(bad(cmd, format!("{server} doesn't keep organizations (update the server)"))),
    }
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.list";
    let (server, reply) = as_me(s, CMD, p, Admin::Orgs)?;
    match reply {
        AdminReply::Orgs(orgs) => Ok(json!({"server": server, "orgs": orgs.iter().map(info_json).collect::<Vec<_>>()})),
        _ => Err(bad(CMD, format!("{server} doesn't keep organizations (update the server)"))),
    }
}

/// Who makes organizations on the server: you in the app (`create`), or its administrators in
/// their dashboard (`dashboard`, for one of them). A server older than the question doesn't
/// answer it: `create` is then null, and making one is tried as before.
fn policy(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.policy";
    let server = crate::account::server_param(CMD, s, p)?;
    let token = s.account_access(CMD, &server)?;
    Ok(match crate::account::ask(s, &server, &token, Some(Admin::OrgPolicy)) {
        Ok((_, Some(AdminReply::OrgPolicy { create, dashboard }))) => {
            json!({"server": server, "create": create, "dashboard": if dashboard.is_empty() { Value::Null } else { json!(dashboard) }})
        }
        _ => json!({"server": server, "create": null, "dashboard": null}),
    })
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.create";
    let name = req_string(CMD, p, "name")?;
    let (server, reply) = as_me(s, CMD, p, Admin::CreateOrg { name })?;
    detail(CMD, &server, reply)
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.info";
    let org = req_string(CMD, p, "org")?;
    let (server, reply) = as_me(s, CMD, p, Admin::OrgDetail { org })?;
    detail(CMD, &server, reply)
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.rename";
    let (org, name) = (req_string(CMD, p, "org")?, req_string(CMD, p, "name")?);
    let (server, reply) = as_me(s, CMD, p, Admin::RenameOrg { org, name })?;
    detail(CMD, &server, reply)
}

fn invite(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.invite";
    let (org, email) = (req_string(CMD, p, "org")?, req_string(CMD, p, "email")?);
    let role = role_param(CMD, p, Some(Role::Member))?;
    let (server, reply) = as_me(s, CMD, p, Admin::Invite { org, email, role })?;
    detail(CMD, &server, reply)
}

fn set_role(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.setRole";
    let (org, email) = (req_string(CMD, p, "org")?, req_string(CMD, p, "email")?);
    let role = role_param(CMD, p, None)?;
    let (server, reply) = as_me(s, CMD, p, Admin::SetRole { org, email, role })?;
    detail(CMD, &server, reply)
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.remove";
    let (org, email) = (req_string(CMD, p, "org")?, req_string(CMD, p, "email")?);
    let (server, reply) = as_me(s, CMD, p, Admin::RemoveMember { org, email })?;
    detail(CMD, &server, reply)
}

fn leave(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.leave";
    let org = req_string(CMD, p, "org")?;
    let server = crate::account::server_param(CMD, s, p)?;
    let email = s.signed_in(&server).map(|a| a.email.clone()).ok_or_else(|| bad(CMD, format!("you aren't signed in to {server}")))?;
    let (server, reply) = as_me(s, CMD, p, Admin::RemoveMember { org, email })?;
    detail(CMD, &server, reply)
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.delete";
    let org = req_string(CMD, p, "org")?;
    let (server, reply) = as_me(s, CMD, p, Admin::DeleteOrg { org })?;
    detail(CMD, &server, reply)
}

fn groups_json(server: &str, list: &[GroupInfo]) -> Value {
    json!({"server": server, "groups": list.iter().map(|g| json!({"group": format!("{}/{}", g.org, g.id), "id": g.id, "org": g.org, "name": g.name, "members": g.members})).collect::<Vec<_>>()})
}

fn groups(cmd: &str, server: &str, reply: AdminReply) -> Result<Value> {
    match reply {
        AdminReply::Groups(list) => Ok(groups_json(server, &list)),
        _ => Err(bad(cmd, format!("{server} doesn't keep groups (update the server)"))),
    }
}

fn group_list(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "group.list";
    let org = req_string(CMD, p, "org")?;
    let (server, reply) = as_me(s, CMD, p, Admin::Groups { org })?;
    groups(CMD, &server, reply)
}

fn group_create(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "group.create";
    let (org, name) = (req_string(CMD, p, "org")?, req_string(CMD, p, "name")?);
    let (server, reply) = as_me(s, CMD, p, Admin::CreateGroup { org, name })?;
    groups(CMD, &server, reply)
}

fn group_members(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "group.setMembers";
    let (org, group) = (req_string(CMD, p, "org")?, req_string(CMD, p, "group")?);
    let group = group.rsplit('/').next().unwrap_or_default().to_string();
    let emails: Vec<String> = p
        .get("emails")
        .and_then(Value::as_array)
        .ok_or_else(|| bad(CMD, "`emails` is a list of email addresses (empty: nobody)"))?
        .iter()
        .filter_map(|e| e.as_str().map(str::to_string))
        .collect();
    let (server, reply) = as_me(s, CMD, p, Admin::SetGroupMembers { org, group, emails })?;
    groups(CMD, &server, reply)
}

fn group_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "group.delete";
    let (org, group) = (req_string(CMD, p, "org")?, req_string(CMD, p, "group")?);
    let group = group.rsplit('/').next().unwrap_or_default().to_string();
    let (server, reply) = as_me(s, CMD, p, Admin::DeleteGroup { org, group })?;
    groups(CMD, &server, reply)
}

fn audit(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "org.audit";
    let org = req_string(CMD, p, "org")?;
    let (server, reply) = as_me(s, CMD, p, Admin::Audit { org })?;
    match reply {
        AdminReply::Audit(entries) => Ok(json!({
            "server": server,
            "entries": entries.iter().map(|e| json!({"at": e.at, "by": e.by, "action": e.action, "file": e.file, "detail": e.detail})).collect::<Vec<_>>(),
        })),
        _ => Err(bad(CMD, format!("{server} doesn't keep a record of what was done (update the server)"))),
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "org.list",
            "Your organizations",
            "{server? (default: the server in Preferences)} → {server, orgs: [{org (its id), name, role: owner|admin|member|guest, members, created}]}: the organizations you are in on the server (signed in: account.signIn); invitations to your email address count as yours from now on",
            false,
            list
        ),
        spec!(
            "org.policy",
            "Who makes organizations",
            "{server?} → {server, create: true|false|null (null: a server older than the question; try org.create), dashboard: the admin dashboard's address (for the server's administrators) or null}: whether you may make an organization in the app, or the server's administrators make them in its admin dashboard",
            false,
            policy
        ),
        spec!(
            "org.create",
            "New organization",
            "{name, server?} → the organization: {org, name, role, members, created, server, people}. You are its owner",
            false,
            create
        ),
        spec!(
            "org.info",
            "Organization",
            "{org, server?} → {org, name, role, members, created, server, people: [{id, email, name, role, pending, added}]}",
            false,
            info
        ),
        spec!("org.rename", "Rename organization", "{org, name, server?} → the organization (owners and admins)", false, rename),
        spec!(
            "org.invite",
            "Invite to organization",
            "{org, email, role? (owner|admin|member|guest; default member), server?} → the organization: the person is in it from the first time they sign in with that address (owners and admins; only owners make owners)",
            false,
            invite
        ),
        spec!(
            "org.setRole",
            "Change role in organization",
            "{org, email, role, server?} → the organization (owners and admins; only owners change an owner or make one; an organization keeps one owner)",
            false,
            set_role
        ),
        spec!(
            "org.remove",
            "Remove from organization",
            "{org, email, server?} → the organization (owners and admins; an admin can't remove an owner)",
            false,
            remove
        ),
        spec!(
            "org.leave",
            "Leave organization",
            "{org, server?} → {server, done: true} (its last owner can't leave: make someone else an owner, or delete it)",
            false,
            leave
        ),
        spec!(
            "org.audit",
            "Organization activity",
            "{org, server?} → {server, entries: [{at, by (email), action (invite, setRole, shareWith, moveFile, transferFile…), file, detail}]}: the last 500 changes in the organization, newest first (owners and admins)",
            false,
            audit
        ),
        spec!(
            "group.list",
            "Groups",
            "{org, server?} → {server, groups: [{group (org/id: what sharing.addGroup takes), id, org, name, members (emails)}]}",
            false,
            group_list
        ),
        spec!("group.create", "New group", "{org, name, server?} → the groups (owners and admins)", false, group_create),
        spec!(
            "group.setMembers",
            "Set group members",
            "{org, group, emails: [..], server?} → the groups (owners and admins): who is in it now; people taken out lose what the group gave them at once",
            false,
            group_members
        ),
        spec!("group.delete", "Delete group", "{org, group, server?} → the groups: what was shared with it goes", false, group_delete),
        spec!("org.delete", "Delete organization", "{org, server?} → {server, done: true} (owners only; there's no undo)", false, delete),
    ]
}
