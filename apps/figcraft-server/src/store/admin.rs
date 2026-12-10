//! What the server's administrators (`superadmins`) read about the whole server, for the admin
//! dashboard: totals and every organization with its counts, one organization in full (people,
//! projects, files, groups, design system, skills, what was done in it), and everyone in any
//! organization. Nothing here changes anything, and nothing here is kept apart from what the
//! organizations, files and audit log already hold.

use std::collections::{BTreeMap, HashMap};

use figcraft_collab::message::{
    Account, AdminAccount, AdminActivity, AdminFile, AdminMember, AdminMembership, AdminOrgDetail, AdminOrgRow, AdminOverview, AdminReply, GroupInfo,
    MAX_ADMIN_ACTIVITY, MAX_ADMIN_ORG_ACTIVITY, OrgDesign, OrgLibrary, OrgSummary, ProjectInfo, Role, SkillInfo,
};
use figcraft_collab_net::hub::OpenFile;

use super::Store;
use super::orgs::Org;

/// What someone who isn't one of the server's administrators is told.
const NOT_SUPERADMIN: &str = "only this server's administrators read this";

fn failed(reason: impl Into<String>) -> AdminReply {
    AdminReply::Failed { reason: reason.into() }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl Store {
    /// The ids of the files in `org`'s projects.
    fn files_of_org(&self, org: &str) -> Vec<&String> {
        self.files.iter().filter(|(_, e)| e.meta.project.as_ref().is_some_and(|p| p.org == org)).map(|(id, _)| id).collect()
    }

    fn summary_of(o: &Org) -> OrgSummary {
        let owners = o.members.iter().filter(|m| m.role == Role::Owner);
        OrgSummary {
            id: o.id.clone(),
            name: o.name.clone(),
            owners: owners.clone().map(|m| m.email.clone()).collect(),
            pending_owners: owners.filter(|m| m.id.is_empty()).map(|m| m.email.clone()).collect(),
            members: count(o.members.len()),
            created: o.created,
        }
    }

    /// The email address of account `id`, as the organizations, the files or the audit log
    /// (`known`, [`Store::audit_emails`]) know it; else the id.
    fn email_of(&self, id: &str, known: &HashMap<String, String>) -> String {
        if id.is_empty() {
            return String::new();
        }
        let in_orgs = self.orgs.iter().flat_map(|o| o.members.iter()).find(|m| m.id == id).map(|m| m.email.clone());
        let in_files =
            || self.files.values().filter_map(|e| e.meta.account.as_ref()).find(|a| a.id == id && !a.email.is_empty()).map(|a| a.email.clone());
        in_orgs.or_else(in_files).or_else(|| known.get(id).cloned()).unwrap_or_else(|| id.to_string())
    }

    /// The server at a glance.
    pub(super) fn admin_overview(&self, me: &Account) -> AdminReply {
        if !self.is_superadmin(me) {
            return failed(NOT_SUPERADMIN);
        }
        // Each address once: signed in if any membership of theirs is tied to their account.
        let mut people: BTreeMap<&str, bool> = BTreeMap::new();
        for m in self.orgs.iter().flat_map(|o| o.members.iter()) {
            *people.entry(m.email.as_str()).or_default() |= !m.id.is_empty();
        }
        let mut orgs: Vec<AdminOrgRow> = self
            .orgs
            .iter()
            .map(|o| {
                let files = self.files_of_org(&o.id);
                AdminOrgRow {
                    summary: Self::summary_of(o),
                    projects: count(o.projects.len()),
                    files: count(files.len()),
                    bytes: files.iter().map(|id| self.bytes(id)).sum(),
                    skills: count(o.skills.len()),
                    design: o.design.library.is_some() || !o.design.docs.is_empty(),
                }
            })
            .collect();
        orgs.sort_by(|a, b| a.summary.name.to_lowercase().cmp(&b.summary.name.to_lowercase()).then_with(|| a.summary.id.cmp(&b.summary.id)));
        let names: BTreeMap<&str, &str> = self.orgs.iter().map(|o| (o.id.as_str(), o.name.as_str())).collect();
        let activity = self
            .audit_entries(None, MAX_ADMIN_ACTIVITY)
            .into_iter()
            .map(|(org, entry)| AdminActivity { org_name: names.get(org.as_str()).map(|n| n.to_string()).unwrap_or_default(), org, entry })
            .collect();
        AdminReply::AdminOverview(Box::new(AdminOverview {
            joined: count(people.values().filter(|j| **j).count()),
            invited: count(people.values().filter(|j| !**j).count()),
            projects: count(self.orgs.iter().map(|o| o.projects.len()).sum()),
            org_files: count(self.files.values().filter(|e| e.meta.project.is_some()).count()),
            files: count(self.files.len()),
            bytes: self.files.keys().map(|id| self.bytes(id)).sum(),
            skills: count(self.orgs.iter().map(|o| o.skills.len()).sum()),
            orgs,
            activity,
        }))
    }

    /// Organization `org` in full.
    pub(super) fn admin_org(&self, me: &Account, org: &str, open: &dyn Fn(&str) -> Option<OpenFile>) -> AdminReply {
        if !self.is_superadmin(me) {
            return failed(NOT_SUPERADMIN);
        }
        let Some(o) = self.orgs.iter().find(|o| o.id == org) else { return failed("there's no such organization here (it may have been deleted)") };
        let known = self.audit_emails();
        let mut members: Vec<AdminMember> = o.members.iter().map(|m| AdminMember { member: m.info(), by: self.email_of(&m.by, &known) }).collect();
        members.sort_by(|a, b| a.member.role.cmp(&b.member.role).then_with(|| a.member.email.cmp(&b.member.email)));
        let file_ids = self.files_of_org(org);
        let mut projects: Vec<ProjectInfo> = o
            .projects
            .iter()
            .map(|p| ProjectInfo {
                id: p.id.clone(),
                org: org.to_string(),
                name: p.name.clone(),
                access: p.access,
                yours: None,
                files: count(
                    file_ids
                        .iter()
                        .filter(|id| self.files.get(**id).and_then(|e| e.meta.project.as_ref()).is_some_and(|q| q.project == p.id))
                        .count(),
                ),
                created: p.created,
            })
            .collect();
        projects.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        let project_name = |id: &str| o.projects.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
        let mut files: Vec<AdminFile> = file_ids
            .iter()
            .filter_map(|id| {
                let e = self.files.get(*id)?;
                Some(AdminFile {
                    info: self.info(id, e, open(id)),
                    project: e.meta.project.as_ref().map(|p| project_name(&p.project)).unwrap_or_default(),
                    owner: e
                        .meta
                        .account
                        .as_ref()
                        .map(|a| if a.email.is_empty() { self.email_of(&a.id, &known) } else { a.email.clone() })
                        .unwrap_or_default(),
                })
            })
            .collect();
        files.sort_by(|a, b| b.info.updated.cmp(&a.info.updated).then_with(|| a.info.name.cmp(&b.info.name)));
        let mut groups: Vec<GroupInfo> =
            o.groups.iter().map(|g| GroupInfo { id: g.id.clone(), org: org.to_string(), name: g.name.clone(), members: g.members.clone() }).collect();
        groups.sort_by_key(|g| g.name.to_lowercase());
        let library = o.design.library.as_ref().map(|file| {
            let entry = self.files.get(file);
            OrgLibrary {
                file: file.clone(),
                name: entry.map(|e| e.meta.name.clone()).unwrap_or_default(),
                version: entry.and_then(|e| e.meta.library.as_ref().map(|l| l.version)).unwrap_or(0),
            }
        });
        let design = OrgDesign {
            org: org.to_string(),
            library,
            review: o.design.review.clone(),
            editable: false,
            choices: Vec::new(),
            docs: o.design.docs.clone(),
        };
        let mut skills: Vec<SkillInfo> = o.skills.iter().map(|k| k.info(self.skill_instructions(org, &k.id))).collect();
        skills.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        for s in &mut skills {
            s.by = self.email_of(&s.by, &known);
        }
        let activity = self.audit_entries(Some(org), MAX_ADMIN_ORG_ACTIVITY).into_iter().map(|(_, e)| e).collect();
        AdminReply::AdminOrg(Box::new(AdminOrgDetail { summary: Self::summary_of(o), members, projects, files, groups, design, skills, activity }))
    }

    /// Everyone in any organization, by email address.
    pub(super) fn admin_accounts(&self, me: &Account) -> AdminReply {
        if !self.is_superadmin(me) {
            return failed(NOT_SUPERADMIN);
        }
        let mut people: BTreeMap<String, AdminAccount> = BTreeMap::new();
        for o in &self.orgs {
            for m in &o.members {
                let a = people.entry(m.email.clone()).or_insert_with(|| AdminAccount {
                    email: m.email.clone(),
                    name: String::new(),
                    joined: false,
                    memberships: Vec::new(),
                });
                if a.name.is_empty() && !m.name.trim().is_empty() {
                    a.name = m.name.clone();
                }
                a.joined |= !m.id.is_empty();
                a.memberships.push(AdminMembership { org: o.id.clone(), org_name: o.name.clone(), role: m.role, pending: m.id.is_empty() });
            }
        }
        let mut list: Vec<AdminAccount> = people.into_values().collect();
        for a in &mut list {
            a.memberships.sort_by_key(|m| m.org_name.to_lowercase());
        }
        AdminReply::AdminAccounts(list)
    }
}
