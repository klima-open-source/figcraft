//! Groups (step 5 of accounts): named sets of an organization's members, by email address, that a
//! file is shared with at once ("Engineering can edit"). The organization's owners and admins make
//! them and say who is in them; its members see them. Someone in a group (and in its organization)
//! gets what the file is shared with the group; taken out of it, or out of the organization, they
//! lose that at once ([`super::sharing`]'s personal links are checked again).

use figcraft_collab::message::{Access, Account, AdminReply, GroupInfo, Role};
use figcraft_collab_net::hub::Handled;
use serde::{Deserialize, Serialize};

use super::sharing::Grant;
use super::{Store, now, token};

/// Most groups in an organization, and most people in a group.
pub const MAX_GROUPS: usize = 200;
pub const MAX_GROUP_MEMBERS: usize = 1_000;

/// A group as kept (in its organization, `orgs.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Group {
    pub id: String,
    pub name: String,
    /// Email addresses, in lower case.
    pub members: Vec<String>,
    pub created: u64,
}

/// Which group a grant is for (`meta.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct GroupRef {
    pub org: String,
    pub id: String,
}

fn failed(reason: impl Into<String>) -> Handled {
    AdminReply::Failed { reason: reason.into() }.into()
}

impl Store {
    /// Whether `who` is in group `g` (and still in its organization).
    pub(super) fn in_group(&self, who: &Account, g: &GroupRef) -> bool {
        if self.role_in(who, &g.org).is_err() {
            return false;
        }
        let email = who.email.to_lowercase();
        self.orgs.iter().find(|o| o.id == g.org).and_then(|o| o.groups.iter().find(|x| x.id == g.id)).is_some_and(|x| x.members.contains(&email))
    }

    /// A group's name, for listings.
    pub(super) fn group_name(&self, g: &GroupRef) -> String {
        self.orgs.iter().find(|o| o.id == g.org).and_then(|o| o.groups.iter().find(|x| x.id == g.id)).map(|x| x.name.clone()).unwrap_or_default()
    }

    pub(super) fn groups(&self, me: &Account, org: &str) -> Handled {
        if let Err(e) = self.role_in(me, org) {
            return failed(e);
        }
        let Some(o) = self.orgs.iter().find(|o| o.id == org) else { return failed("there's no such organization here") };
        let mut list: Vec<GroupInfo> =
            o.groups.iter().map(|g| GroupInfo { id: g.id.clone(), org: org.to_string(), name: g.name.clone(), members: g.members.clone() }).collect();
        list.sort_by_key(|g| g.name.to_lowercase());
        AdminReply::Groups(list).into()
    }

    fn manages_org(&self, me: &Account, org: &str) -> Result<(), String> {
        match self.role_in(me, org)? {
            Role::Owner | Role::Admin => Ok(()),
            _ => Err("only the organization's owners and admins manage its groups".into()),
        }
    }

    pub(super) fn create_group(&mut self, me: &Account, org: &str, name: &str) -> Handled {
        if let Err(e) = self.manages_org(me, org) {
            return failed(e);
        }
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(100).collect();
        if name.is_empty() {
            return failed("a group needs a name");
        }
        let id = match token::file_id() {
            Ok(id) => id,
            Err(e) => return failed(e),
        };
        let made = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            if o.groups.len() >= MAX_GROUPS {
                return Err(format!("an organization has at most {MAX_GROUPS} groups"));
            }
            if o.groups.iter().any(|g| g.name.eq_ignore_ascii_case(&name)) {
                return Err(format!("there's a group called {name} already"));
            }
            o.groups.push(Group { id, name, members: Vec::new(), created: now() });
            Ok(())
        });
        match made {
            Ok(()) => self.groups(me, org),
            Err(e) => failed(e),
        }
    }

    /// The files shared with group `g`.
    fn files_of_group(&self, g: &GroupRef) -> Vec<String> {
        self.files.iter().filter(|(_, e)| e.meta.people.iter().any(|x| x.group.as_ref() == Some(g))).map(|(id, _)| id.clone()).collect()
    }

    pub(super) fn set_group_members(&mut self, me: &Account, org: &str, group: &str, emails: &[String]) -> Handled {
        if let Err(e) = self.manages_org(me, org) {
            return failed(e);
        }
        let mut members: Vec<String> = emails.iter().map(|e| e.trim().to_lowercase()).filter(|e| e.contains('@') && e.len() <= 254).collect();
        members.sort();
        members.dedup();
        if members.len() > MAX_GROUP_MEMBERS {
            return failed(format!("a group has at most {MAX_GROUP_MEMBERS} people"));
        }
        let changed = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            let g = o.groups.iter_mut().find(|g| g.id == group).ok_or("there's no such group (it may have been deleted)")?;
            g.members = members;
            Ok(())
        });
        if let Err(e) = changed {
            return failed(e);
        }
        let files = self.files_of_group(&GroupRef { org: org.into(), id: group.into() });
        let revoked = self.recheck(&files);
        let mut h = self.groups(me, org);
        h.revoked = revoked;
        h
    }

    pub(super) fn delete_group(&mut self, me: &Account, org: &str, group: &str) -> Handled {
        if let Err(e) = self.manages_org(me, org) {
            return failed(e);
        }
        let g = GroupRef { org: org.into(), id: group.into() };
        let files = self.files_of_group(&g);
        // What was shared with it goes with it.
        for file in &files {
            let _ = self.change_meta(file, |m| {
                m.people.retain(|x| x.group.as_ref() != Some(&g));
                Ok(())
            });
        }
        if let Err(e) = self.change_orgs(|orgs| {
            orgs.iter_mut().filter(|o| o.id == org).for_each(|o| o.groups.retain(|x| x.id != group));
            Ok(())
        }) {
            return failed(e);
        }
        let revoked = self.recheck(&files);
        let mut h = self.groups(me, org);
        h.revoked = revoked;
        h
    }

    /// Share `file` with group `group` of `org` (`None`: stop). Its owner and editors, who must be
    /// in that organization (not guests).
    pub(super) fn share_with_group(&mut self, me: &Account, file: &str, org: &str, group: &str, access: Option<Access>) -> Handled {
        if !self.files.contains_key(file) {
            return failed("this file isn't on the server (it may have been removed)");
        }
        if self.access_to(me, file) != Some(Access::Edit) {
            return failed("only the file's owner and its editors share it");
        }
        match self.role_in(me, org) {
            Ok(Role::Guest) => return failed("guests don't share with the organization's groups"),
            Ok(_) => {}
            Err(e) => return failed(e),
        }
        let g = GroupRef { org: org.into(), id: group.into() };
        let exists = self.orgs.iter().find(|o| o.id == org).is_some_and(|o| o.groups.iter().any(|x| x.id == group));
        if !exists {
            return failed("there's no such group (it may have been deleted)");
        }
        let by = me.id.clone();
        let changed = self.change_meta(file, |m| {
            match (m.people.iter().position(|x| x.group.as_ref() == Some(&g)), access) {
                (Some(i), None) => {
                    m.people.remove(i);
                }
                (Some(i), Some(a)) => m.people[i].access = a,
                (None, None) => return Err("the file isn't shared with that group".into()),
                (None, Some(a)) => m.people.push(Grant {
                    id: String::new(),
                    email: String::new(),
                    name: String::new(),
                    access: a,
                    added: now(),
                    by,
                    group: Some(g.clone()),
                }),
            }
            Ok(())
        });
        if let Err(e) = changed {
            return failed(e);
        }
        let revoked = self.recheck(&[file.to_string()]);
        let mut h = self.sharing(me, file);
        h.revoked = revoked;
        h
    }
}
