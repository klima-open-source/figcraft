//! Organizations (`orgs.json`): people signed in with accounts ([`super::accounts`]) make
//! organizations and invite others by email address, each with a role. An invitation is a
//! membership waiting for its person: the first time someone signed in with that (verified) address
//! asks about their organizations, it becomes theirs, tied to their account's id from then on.
//!
//! What each role may do:
//! - **Owner**: everything, deleting the organization too. An organization always keeps one.
//! - **Admin**: rename it, invite, change roles and remove members, but not touch an owner or make one.
//! - **Member** and **Guest**: see the organization and who is in it; leave it.
//!
//! Projects and files in an organization build on this later.
//!
//! The server's administrators (its `superadmins` setting, by email address) see every
//! organization, make one for an owner, give one another owner and delete any. Once there are
//! administrators, nobody else makes an organization.

use figcraft_collab::message::{Account, AdminReply, MAX_ORG_MEMBERS, MAX_ORGS, OrgDetail, OrgInfo, OrgMember, OrgSummary, Role};
use serde::{Deserialize, Serialize};

use super::{ORGS, Store, now, token, write_json};

/// Most organizations a server keeps.
pub const MAX_SERVER_ORGS: usize = 10_000;

/// An organization as kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Org {
    pub id: String,
    pub name: String,
    pub created: u64,
    pub members: Vec<Member>,
    /// Its projects ([`super::projects`]).
    #[serde(default)]
    pub projects: Vec<super::projects::Project>,
    /// Its groups ([`super::groups`]).
    #[serde(default)]
    pub groups: Vec<super::groups::Group>,
    /// Its design system ([`super::design`]).
    #[serde(default, skip_serializing_if = "super::design::Design::is_empty")]
    pub design: super::design::Design,
    /// Its skills ([`super::skills`]); their contents are in files of their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<super::skills::Kept>,
}

/// Someone in an organization (or invited to it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Member {
    /// Their account's id at the provider; empty while the invitation waits for them.
    #[serde(default)]
    pub id: String,
    /// Their email address, in lower case.
    pub email: String,
    #[serde(default)]
    pub name: String,
    pub role: Role,
    /// When they were added, and by whom (an account id).
    pub added: u64,
    #[serde(default)]
    pub by: String,
}

impl Member {
    /// Whether this membership is `me`'s: their account, or an invitation to their address.
    fn is(&self, me: &Account) -> bool {
        if self.id.is_empty() { !me.email.is_empty() && self.email == me.email.to_lowercase() } else { self.id == me.id }
    }

    pub(super) fn info(&self) -> OrgMember {
        OrgMember {
            id: self.id.clone(),
            email: self.email.clone(),
            name: self.name.clone(),
            role: self.role,
            pending: self.id.is_empty(),
            added: self.added,
        }
    }
}

impl Org {
    fn info(&self, role: Role) -> OrgInfo {
        OrgInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            role,
            members: u32::try_from(self.members.len()).unwrap_or(u32::MAX),
            created: self.created,
        }
    }

    fn owners(&self) -> usize {
        self.members.iter().filter(|m| m.role == Role::Owner).count()
    }
}

/// A name for an organization: trimmed, without control characters, at most 100 characters.
fn clean(name: &str) -> Result<String, String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(100).collect();
    if n.is_empty() { Err("an organization needs a name".into()) } else { Ok(n) }
}

/// An email address as members are matched by: trimmed, lower case, one `@` with something on
/// both sides.
fn clean_email(email: &str) -> Result<String, String> {
    let e = email.trim().to_lowercase();
    let ok = e.len() <= 254
        && !e.chars().any(|c| c.is_whitespace() || c.is_control())
        && e.split('@').count() == 2
        && !e.starts_with('@')
        && !e.ends_with('@');
    if ok { Ok(e) } else { Err(format!("{} isn't an email address", email.trim())) }
}

fn failed(reason: impl Into<String>) -> AdminReply {
    AdminReply::Failed { reason: reason.into() }
}

impl Store {
    /// Read `orgs.json` (at startup).
    pub(super) fn load_orgs(&mut self) {
        self.orgs = self.read_list(ORGS);
    }

    fn save_orgs(&self) -> Result<(), String> {
        write_json(&self.root.join(ORGS), &self.orgs).map_err(|e| format!("couldn't keep the organizations: {e}"))
    }

    /// Change the organizations with `f` and keep them; nothing changes when `f` fails or they
    /// can't be written.
    pub(super) fn change_orgs<T>(&mut self, f: impl FnOnce(&mut Vec<Org>) -> Result<T, String>) -> Result<T, String> {
        let before = self.orgs.clone();
        let out = f(&mut self.orgs)?;
        if let Err(e) = self.save_orgs() {
            self.orgs = before;
            return Err(e);
        }
        Ok(out)
    }

    /// `me`'s organizations, their invitations taken up (tied to their account from now on).
    pub(super) fn orgs_of(&mut self, me: &Account) -> AdminReply {
        let waiting = self.orgs.iter().any(|o| o.members.iter().any(|m| m.id.is_empty() && m.is(me)));
        if waiting {
            let taken = self.change_orgs(|orgs| {
                for m in orgs.iter_mut().flat_map(|o| o.members.iter_mut()).filter(|m| m.id.is_empty() && m.is(me)) {
                    m.id.clone_from(&me.id);
                    m.name.clone_from(&me.name);
                }
                Ok(())
            });
            if let Err(e) = taken {
                log::warn!("organizations: couldn't take up {}'s invitations: {e}", me.id);
            }
        }
        let mut list: Vec<OrgInfo> = self.orgs.iter().filter_map(|o| o.members.iter().find(|m| m.is(me)).map(|m| o.info(m.role))).collect();
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        AdminReply::Orgs(list)
    }

    pub(super) fn create_org(&mut self, me: &Account, name: &str) -> AdminReply {
        if !self.cfg.superadmins.is_empty() && !self.is_superadmin(me) {
            return failed(NOT_SUPERADMIN_CREATE);
        }
        let name = match clean(name) {
            Ok(n) => n,
            Err(e) => return failed(e),
        };
        if self.orgs.iter().filter(|o| o.members.iter().any(|m| m.id == me.id && m.role == Role::Owner)).count() >= MAX_ORGS {
            return failed(format!("you own {MAX_ORGS} organizations already, the most one person may"));
        }
        if self.orgs.len() >= MAX_SERVER_ORGS {
            return failed("this server keeps no more organizations");
        }
        let id = match token::file_id() {
            Ok(id) => id,
            Err(e) => return failed(e),
        };
        let t = now();
        let owner =
            Member { id: me.id.clone(), email: me.email.to_lowercase(), name: me.name.clone(), role: Role::Owner, added: t, by: me.id.clone() };
        let org = Org {
            id: id.clone(),
            name,
            created: t,
            members: vec![owner],
            projects: Vec::new(),
            groups: Vec::new(),
            design: Default::default(),
            skills: Vec::new(),
        };
        match self.change_orgs(|orgs| {
            orgs.push(org);
            Ok(())
        }) {
            Ok(()) => {
                log::info!("event=org_created org={id} account={}", me.id);
                self.org_detail(me, &id)
            }
            Err(e) => failed(e),
        }
    }

    /// `me`'s role in organization `org`, or why they have none.
    pub(super) fn role_in(&self, me: &Account, org: &str) -> Result<Role, String> {
        let o = self.orgs.iter().find(|o| o.id == org).ok_or("there's no such organization here (it may have been deleted)")?;
        o.members.iter().find(|m| m.is(me)).map(|m| m.role).ok_or_else(|| "you aren't in that organization".to_string())
    }

    pub(super) fn org_detail(&self, me: &Account, org: &str) -> AdminReply {
        let role = match self.role_in(me, org) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        let Some(o) = self.orgs.iter().find(|o| o.id == org) else { return failed("there's no such organization here") };
        let mut members: Vec<OrgMember> = o.members.iter().map(Member::info).collect();
        members.sort_by(|a, b| a.role.cmp(&b.role).then_with(|| a.email.cmp(&b.email)));
        AdminReply::Org(Box::new(OrgDetail { info: o.info(role), members }))
    }

    pub(super) fn rename_org(&mut self, me: &Account, org: &str, name: &str) -> AdminReply {
        match self.role_in(me, org) {
            Ok(Role::Owner | Role::Admin) => {}
            Ok(_) => return failed("only its owners and admins rename an organization"),
            Err(e) => return failed(e),
        }
        let name = match clean(name) {
            Ok(n) => n,
            Err(e) => return failed(e),
        };
        match self.change_orgs(|orgs| {
            orgs.iter_mut().filter(|o| o.id == org).for_each(|o| o.name.clone_from(&name));
            Ok(())
        }) {
            Ok(()) => self.org_detail(me, org),
            Err(e) => failed(e),
        }
    }

    /// Whether someone with role `mine` may give role `to` to, or take it from, someone with role
    /// `theirs` (`None`: someone new).
    fn may_manage(mine: Role, theirs: Option<Role>, to: Option<Role>) -> Result<(), String> {
        match mine {
            Role::Owner => Ok(()),
            Role::Admin if theirs == Some(Role::Owner) => Err("only an owner changes or removes an owner".into()),
            Role::Admin if to == Some(Role::Owner) => Err("only an owner makes someone an owner".into()),
            Role::Admin => Ok(()),
            _ => Err("only its owners and admins manage who is in an organization".into()),
        }
    }

    pub(super) fn invite(&mut self, me: &Account, org: &str, email: &str, role: Role) -> AdminReply {
        let mine = match self.role_in(me, org) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        let email = match clean_email(email) {
            Ok(e) => e,
            Err(e) => return failed(e),
        };
        if let Err(e) = Self::may_manage(mine, None, Some(role)) {
            return failed(e);
        }
        let by = me.id.clone();
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            if o.members.iter().any(|m| m.email == email) {
                return Err(format!("{email} is in the organization already: change their role instead"));
            }
            if o.members.len() >= MAX_ORG_MEMBERS {
                return Err(format!("an organization has at most {MAX_ORG_MEMBERS} members"));
            }
            o.members.push(Member { id: String::new(), email: email.clone(), name: String::new(), role, added: now(), by });
            Ok(())
        });
        match done {
            Ok(()) => {
                log::info!("event=org_invited org={org} account={} role={}", me.id, role.id());
                self.org_detail(me, org)
            }
            Err(e) => failed(e),
        }
    }

    pub(super) fn set_role(&mut self, me: &Account, org: &str, email: &str, role: Role) -> AdminReply {
        let mine = match self.role_in(me, org) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        let email = email.trim().to_lowercase();
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            let owners = o.owners();
            let m = o.members.iter_mut().find(|m| m.email == email).ok_or_else(|| format!("{email} isn't in the organization"))?;
            Self::may_manage(mine, Some(m.role), Some(role))?;
            if m.role == Role::Owner && role != Role::Owner && owners == 1 {
                return Err("an organization keeps at least one owner: make someone else an owner first".into());
            }
            m.role = role;
            Ok(())
        });
        match done {
            Ok(()) => self.org_detail(me, org),
            Err(e) => failed(e),
        }
    }

    /// Remove `email` from `org` (`me` leaving it when it is their own address).
    pub(super) fn remove_member(&mut self, me: &Account, org: &str, email: &str) -> AdminReply {
        let mine = match self.role_in(me, org) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        let email = email.trim().to_lowercase();
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            let owners = o.owners();
            let i = o.members.iter().position(|m| m.email == email).ok_or_else(|| format!("{email} isn't in the organization"))?;
            let them = &o.members[i];
            if !them.is(me) {
                Self::may_manage(mine, Some(them.role), None)?;
            }
            if them.role == Role::Owner && owners == 1 {
                return Err("an organization keeps at least one owner: make someone else an owner first, or delete it".into());
            }
            o.members.remove(i);
            Ok(())
        });
        match done {
            Ok(()) => {
                log::info!("event=org_removed org={org} account={}", me.id);
                // Who left can't see it any more.
                if self.role_in(me, org).is_ok() { self.org_detail(me, org) } else { AdminReply::Done }
            }
            Err(e) => failed(e),
        }
    }

    pub(super) fn delete_org(&mut self, me: &Account, org: &str) -> AdminReply {
        match self.role_in(me, org) {
            Ok(Role::Owner) => {}
            _ if self.is_superadmin(me) && self.orgs.iter().any(|o| o.id == org) => {}
            Ok(_) => return failed("only an owner deletes an organization"),
            Err(e) => return failed(e),
        }
        match self.change_orgs(|orgs| {
            orgs.retain(|o| o.id != org);
            Ok(())
        }) {
            Ok(()) => {
                self.drop_org_skills(org);
                log::info!("event=org_deleted org={org} account={}", me.id);
                AdminReply::Done
            }
            Err(e) => failed(e),
        }
    }

    /// Who may make organizations in the app, for `me`: anyone when the server has no
    /// administrators, else only they; and the dashboard's address for an administrator.
    pub(super) fn org_policy(&self, me: &Account) -> AdminReply {
        let admin = self.is_superadmin(me);
        let create = self.cfg.superadmins.is_empty() || admin;
        let dashboard = if admin { self.cfg.dashboard.clone() } else { String::new() };
        AdminReply::OrgPolicy { create, dashboard }
    }

    /// Whether `me` is one of the server's administrators (`superadmins`).
    pub(super) fn is_superadmin(&self, me: &Account) -> bool {
        let email = me.email.trim().to_lowercase();
        !email.is_empty() && self.cfg.superadmins.contains(&email)
    }

    /// Every organization, by name (the server's administrators).
    pub(super) fn all_orgs(&self, me: &Account) -> AdminReply {
        if !self.is_superadmin(me) {
            return failed(NOT_SUPERADMIN);
        }
        let mut list: Vec<OrgSummary> = self
            .orgs
            .iter()
            .map(|o| {
                let owners = o.members.iter().filter(|m| m.role == Role::Owner);
                OrgSummary {
                    id: o.id.clone(),
                    name: o.name.clone(),
                    owners: owners.clone().map(|m| m.email.clone()).collect(),
                    pending_owners: owners.filter(|m| m.id.is_empty()).map(|m| m.email.clone()).collect(),
                    members: u32::try_from(o.members.len()).unwrap_or(u32::MAX),
                    created: o.created,
                }
            })
            .collect();
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        AdminReply::AllOrgs(list)
    }

    /// Make an organization named `name` whose owner is `owner` (an email address, an invitation
    /// until they sign in): its id (the server's administrators).
    pub(super) fn create_org_for(&mut self, me: &Account, name: &str, owner: &str) -> Result<String, String> {
        if !self.is_superadmin(me) {
            return Err(NOT_SUPERADMIN.into());
        }
        let name = clean(name)?;
        let owner = clean_email(owner)?;
        if self.orgs.len() >= MAX_SERVER_ORGS {
            return Err("this server keeps no more organizations".into());
        }
        let id = token::file_id()?;
        let t = now();
        let member = Member { id: String::new(), email: owner, name: String::new(), role: Role::Owner, added: t, by: me.id.clone() };
        let org = Org {
            id: id.clone(),
            name,
            created: t,
            members: vec![member],
            projects: Vec::new(),
            groups: Vec::new(),
            design: Default::default(),
            skills: Vec::new(),
        };
        self.change_orgs(|orgs| {
            orgs.push(org);
            Ok(())
        })?;
        log::info!("event=org_created org={id} account={} for_owner=1", me.id);
        Ok(id)
    }

    /// Make `email` an owner of `org`: a member's role changes, someone new is invited as owner
    /// (the server's administrators).
    pub(super) fn set_org_owner(&mut self, me: &Account, org: &str, email: &str) -> AdminReply {
        if !self.is_superadmin(me) {
            return failed(NOT_SUPERADMIN);
        }
        let email = match clean_email(email) {
            Ok(e) => e,
            Err(e) => return failed(e),
        };
        let by = me.id.clone();
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            if let Some(m) = o.members.iter_mut().find(|m| m.email == email) {
                m.role = Role::Owner;
                return Ok(());
            }
            if o.members.len() >= MAX_ORG_MEMBERS {
                return Err(format!("an organization has at most {MAX_ORG_MEMBERS} members"));
            }
            o.members.push(Member { id: String::new(), email: email.clone(), name: String::new(), role: Role::Owner, added: now(), by });
            Ok(())
        });
        match done {
            Ok(()) => {
                log::info!("event=org_owner_set org={org} account={}", me.id);
                self.all_orgs(me)
            }
            Err(e) => failed(e),
        }
    }

    /// Whether `email` is in organization `org` already.
    pub(super) fn in_org(&self, org: &str, email: &str) -> bool {
        let email = email.trim().to_lowercase();
        self.orgs.iter().find(|o| o.id == org).is_some_and(|o| o.members.iter().any(|m| m.email == email))
    }
}

/// What someone who isn't one of the server's administrators is told.
const NOT_SUPERADMIN: &str = "only this server's administrators do that";
const NOT_SUPERADMIN_CREATE: &str = "organizations are created by this server's administrators";
