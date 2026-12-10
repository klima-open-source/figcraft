//! What was done (step 5 of accounts): every change made on an account connection that succeeded
//! is appended to `audit.jsonl` in the data directory, one JSON object a line: when, who (their
//! account id and email address), the request's name, its organization and file, and what else was
//! asked (email addresses, roles, access levels, names; never a token or a document). An
//! organization's owners and admins read its entries back, newest first; the operator reads the
//! file itself.

use std::fs::OpenOptions;
use std::io::Write;

use figcraft_collab::message::{Account, Admin, AdminReply, AuditEntry, Role};
use figcraft_collab_net::hub::Handled;
use serde::{Deserialize, Serialize};

use super::{Store, disk, now};

pub const AUDIT: &str = "audit.jsonl";

/// Most entries one read returns, and most bytes of the file read.
pub const MAX_AUDIT: usize = 500;
const MAX_READ: u64 = 32 << 20;

/// One line of `audit.jsonl`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Line {
    at: u64,
    account: String,
    email: String,
    action: String,
    #[serde(default)]
    org: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    detail: String,
}

fn access(a: Option<figcraft_collab::message::Access>) -> &'static str {
    a.map_or("none", figcraft_collab::message::Access::id)
}

impl Store {
    /// What `req` changes, to record: (action, organization, file, detail). `None` for requests that
    /// only read.
    fn what(&self, req: &Admin) -> Option<(&'static str, String, String, String)> {
        let org_of = |file: &str| self.files.get(file).and_then(|e| e.meta.project.as_ref().map(|p| p.org.clone())).unwrap_or_default();
        Some(match req {
            Admin::Publish { name, .. } => ("publish", String::new(), String::new(), name.clone()),
            Admin::Rename { file, name } => ("rename", org_of(file), file.clone(), name.clone()),
            Admin::Remove { file } => ("remove", org_of(file), file.clone(), String::new()),
            Admin::CreateLink { file, access: a, .. } => ("createLink", org_of(file), file.clone(), a.id().into()),
            Admin::Revoke { file, link } => ("revoke", org_of(file), file.clone(), link.clone()),
            Admin::CreateOrg { name } => ("createOrg", String::new(), String::new(), name.clone()),
            Admin::CreateOrgFor { name, owner } => ("createOrgFor", String::new(), String::new(), format!("{name} {owner}")),
            Admin::SetOrgOwner { org, email } => ("setOrgOwner", org.clone(), String::new(), email.clone()),
            Admin::RenameOrg { org, name } => ("renameOrg", org.clone(), String::new(), name.clone()),
            Admin::Invite { org, email, role } => ("invite", org.clone(), String::new(), format!("{email} {}", role.id())),
            Admin::SetRole { org, email, role } => ("setRole", org.clone(), String::new(), format!("{email} {}", role.id())),
            Admin::RemoveMember { org, email } => ("removeMember", org.clone(), String::new(), email.clone()),
            Admin::DeleteOrg { org } => ("deleteOrg", org.clone(), String::new(), String::new()),
            Admin::CreateProject { org, name, access: a } => ("createProject", org.clone(), String::new(), format!("{name} {}", access(*a))),
            Admin::UpdateProject { org, project, name, access: a } => {
                ("updateProject", org.clone(), String::new(), format!("{project} {} {}", name.clone().unwrap_or_default(), a.map_or("", access)))
            }
            Admin::DeleteProject { org, project } => ("deleteProject", org.clone(), String::new(), project.clone()),
            Admin::MoveFile { file, org, project } => {
                ("moveFile", if org.is_empty() { org_of(file) } else { org.clone() }, file.clone(), project.clone())
            }
            Admin::ShareWith { file, email, access: a } => ("shareWith", org_of(file), file.clone(), format!("{email} {}", access(*a))),
            Admin::SetGeneralAccess { file, access: a } => ("setGeneralAccess", org_of(file), file.clone(), access(*a).into()),
            Admin::TransferFile { file, email } => ("transferFile", org_of(file), file.clone(), email.clone()),
            Admin::CreateGroup { org, name } => ("createGroup", org.clone(), String::new(), name.clone()),
            Admin::SetGroupMembers { org, group, emails } => ("setGroupMembers", org.clone(), String::new(), format!("{group} {}", emails.join(","))),
            Admin::DeleteGroup { org, group } => ("deleteGroup", org.clone(), String::new(), group.clone()),
            Admin::ShareWithGroup { file, org, group, access: a } => ("shareWithGroup", org.clone(), file.clone(), format!("{group} {}", access(*a))),
            Admin::SetOrgDesignSystem { org, library, review, .. } => {
                ("setOrgDesignSystem", org.clone(), library.clone().unwrap_or_default(), format!("{} grid {}", review.preset.id(), review.grid()))
            }
            Admin::UploadSkill { org, file, .. } => ("uploadSkill", org.clone(), String::new(), file.clone()),
            Admin::DeleteSkill { org, skill } => ("deleteSkill", org.clone(), String::new(), skill.clone()),
            _ => return None,
        })
    }

    /// Note `req`'s change, made by `me` (its organization worked out before the change, so a file
    /// moved out still counts in the organization it left).
    pub(super) fn before_change(&self, req: &Admin) -> Option<(&'static str, String, String, String)> {
        self.what(req)
    }

    /// Append what `me` did to `audit.jsonl`. A failure to write is logged, not refused: the change
    /// is made already.
    pub(super) fn record(&self, me: &Account, (action, org, file, detail): (&'static str, String, String, String)) {
        let line = Line { at: now(), account: me.id.clone(), email: me.email.clone(), action: action.into(), org, file, detail };
        let written = serde_json::to_string(&line).map_err(|e| e.to_string()).and_then(|mut text| {
            text.push('\n');
            let mut f = OpenOptions::new().create(true).append(true).open(self.root.join(AUDIT)).map_err(|e| e.to_string())?;
            f.write_all(text.as_bytes()).and_then(|()| f.sync_data()).map_err(|e| e.to_string())
        });
        if let Err(e) = written {
            log::error!("couldn't append to {AUDIT}: {e}");
        }
    }

    /// `org`'s entries, newest first (its owners and admins).
    pub(super) fn audit(&self, me: &Account, org: &str) -> Handled {
        match self.role_in(me, org) {
            Ok(Role::Owner | Role::Admin) => {}
            Ok(_) => return AdminReply::Failed { reason: "only the organization's owners and admins read what was done in it".into() }.into(),
            Err(e) => return AdminReply::Failed { reason: e }.into(),
        }
        let out = self.audit_entries(Some(org), MAX_AUDIT).into_iter().map(|(_, e)| e).collect();
        AdminReply::Audit(out).into()
    }

    /// The email address each account that changed something had then, by account id (the server's
    /// administrators aren't in the organizations they make, so this is where theirs is known).
    pub(super) fn audit_emails(&self) -> std::collections::HashMap<String, String> {
        let path = self.root.join(AUDIT);
        let bytes = if path.exists() { disk::read_capped(&path, MAX_READ).unwrap_or_default() } else { Vec::new() };
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|l| serde_json::from_str::<Line>(l).ok())
            .filter(|l| !l.account.is_empty() && !l.email.is_empty())
            .map(|l| (l.account, l.email))
            .collect()
    }

    /// The latest `max` entries, newest first, each with its organization: those of `org`, or of
    /// the whole server (`None`).
    pub(super) fn audit_entries(&self, org: Option<&str>, max: usize) -> Vec<(String, AuditEntry)> {
        let path = self.root.join(AUDIT);
        let bytes = if path.exists() { disk::read_capped(&path, MAX_READ).unwrap_or_default() } else { Vec::new() };
        let text = String::from_utf8_lossy(&bytes);
        let mut out: Vec<(String, AuditEntry)> = text
            .lines()
            .rev()
            .filter_map(|l| serde_json::from_str::<Line>(l).ok())
            .filter(|l| org.is_none_or(|o| l.org == o))
            .take(max)
            .map(|l| (l.org, AuditEntry { at: l.at, by: l.email, action: l.action, file: l.file, detail: l.detail }))
            .collect();
        out.sort_by_key(|(_, e)| std::cmp::Reverse(e.at));
        out
    }
}
