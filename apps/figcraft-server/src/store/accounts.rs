//! Accounts in the store ([`crate::accounts`]): a person signed in publishes files they own, lists
//! them from any computer, and manages them (links, codes, renaming, removal) without owner tokens.
//! A file's owner is the identity provider's id for them (`meta.json`'s `account`), never their
//! email address, which can change.

use figcraft_collab::message::{Account, Accounts, Admin, AdminReply, FileInfo, MAX_MINE};
use figcraft_collab_net::hub::{Handled, OpenFile};

use super::{IpAddr, Store, now};
use crate::abuse::Action;
use crate::accounts::Verifier;
use crate::mail::Notice;

/// What an account connection is told on a server without accounts.
pub const NO_ACCOUNTS: &str = "this server doesn't take accounts (its operator can turn them on with accounts_password_base or accounts_issuer)";

impl Store {
    /// Check sign-ins with `verifier`: the server takes accounts from now on.
    pub fn set_accounts(&mut self, verifier: Verifier) {
        self.accounts = Some(verifier);
    }

    /// Mail people invited to an organization or shared a file with, through `mailer`.
    pub fn set_mailer(&mut self, mailer: crate::mail::Mailer) {
        self.mailer = Some(mailer);
    }

    /// Take sign-ins with an email address and a password too, checked with `verifier`.
    pub fn set_password(&mut self, verifier: crate::password::PasswordVerifier) {
        self.password = Some(verifier);
    }

    /// Tell the app to sign in with the identity provider (`true`, the default) or only with an
    /// email address and a password (`accounts_sign_in = "password"`).
    pub fn set_provider_sign_in(&mut self, advertised: bool) {
        self.provider_advertised = advertised;
    }

    /// Make accounts at the sign-in service for people invited from outside, with `provisioner`.
    pub fn set_provisioner(&mut self, provisioner: crate::provision::Provisioner) {
        self.provisioner = Some(provisioner);
    }

    /// What to run with an account connection's token before the hub looks at it: ask the sign-in
    /// service who a password sign-in is (see [`crate::password`]).
    pub(super) fn password_precheck(&self) -> Option<figcraft_collab_net::hub::AccountPrecheck> {
        let p = self.password.clone()?;
        let provider = self.accounts.is_some();
        Some(std::sync::Arc::new(move |token: &str| {
            if !(provider && crate::password::is_provider_token(token)) {
                p.warm(token);
            }
        }))
    }

    /// The address `req` would invite if it succeeds, when it should get an account at the
    /// sign-in service: not tied to an account here yet (nobody signed in with it), not `me`.
    fn provision_for(&self, me: &Account, req: &Admin) -> Option<String> {
        self.provisioner.as_ref()?;
        let email = match req {
            Admin::Invite { email, .. } | Admin::SetOrgOwner { email, .. } => email,
            Admin::CreateOrgFor { owner, .. } => owner,
            _ => return None,
        };
        let to = email.trim().to_lowercase();
        let known = self.orgs.iter().flat_map(|o| &o.members).any(|m| m.email == to && !m.id.is_empty());
        (to != me.email.to_lowercase() && !known).then_some(to)
    }

    /// Queue `email` for an account at the sign-in service, asked by `me`.
    fn provision(&mut self, me: &Account, email: Option<String>) {
        let now = self.clock();
        if let (Some(p), Some(email)) = (self.provisioner.as_mut(), email) {
            p.request(me, &email, now);
        }
    }

    /// The mail `req` would send if it succeeds, and to whom: an invitation, or a file shared with
    /// someone it wasn't shared with (a changed access mails nobody), never to `me`.
    fn mail_for(&self, me: &Account, req: &Admin) -> Option<(String, Notice)> {
        self.mailer.as_ref()?;
        let (email, notice) = match req {
            Admin::Invite { org, email, role } => {
                let o = self.orgs.iter().find(|o| &o.id == org)?;
                (email, Notice::Invite { org: o.name.clone(), role: *role })
            }
            Admin::CreateOrgFor { name, owner } => {
                (owner, Notice::Invite { org: name.trim().to_string(), role: figcraft_collab::message::Role::Owner })
            }
            Admin::SetOrgOwner { org, email } => {
                let o = self.orgs.iter().find(|o| &o.id == org)?;
                if self.in_org(org, email) {
                    return None;
                }
                (email, Notice::Invite { org: o.name.clone(), role: figcraft_collab::message::Role::Owner })
            }
            Admin::ShareWith { file, email, access: Some(access) } => {
                let meta = &self.files.get(file)?.meta;
                let to = email.trim().to_lowercase();
                if meta.people.iter().any(|g| g.group.is_none() && g.email == to) {
                    return None;
                }
                (email, Notice::Share { file: meta.name.clone(), access: *access })
            }
            _ => return None,
        };
        let to = email.trim().to_lowercase();
        (to != me.email.to_lowercase()).then_some((to, notice))
    }

    /// An account connection with `token` (empty: it only asks where people sign in).
    pub(super) fn open_account(&mut self, ip: IpAddr, token: &str) -> Result<Accounts, String> {
        if self.accounts.is_none() && self.password.is_none() {
            return Err(NO_ACCOUNTS.into());
        }
        let (issuer, resource) = match &self.accounts {
            Some(v) if self.provider_advertised => (v.config().issuer.clone(), v.config().resource.clone()),
            _ => Default::default(),
        };
        let password = self.password.as_ref().map(|p| p.config().base.clone()).unwrap_or_default();
        if token.trim().is_empty() {
            return Ok(Accounts { issuer, resource, me: None, password });
        }
        // A provider's token is checked with its keys; any other with the sign-in service (what it
        // answered, asked before the hub took the connection: `password_precheck`).
        let checked = match (&self.accounts, &self.password) {
            (Some(v), None) => v.verify(token, now()),
            (Some(v), Some(_)) if crate::password::is_provider_token(token) => v.verify(token, now()),
            (_, Some(p)) => p.verify(token),
            (None, None) => Err(NO_ACCOUNTS.into()),
        };
        // A wrong token costs the address as a refused admin request does (not a service that
        // couldn't be reached).
        let me = checked.inspect_err(|e| {
            if e != crate::password::UNREACHABLE {
                self.abuse.allow(ip, Action::Admin, self.clock());
            }
        })?;
        log::info!("event=signed_in ip={ip} account={}", me.id);
        Ok(Accounts { issuer, resource, me: Some(me), password })
    }

    /// Whether `me` published `file`.
    pub(super) fn account_owns(&self, me: &Account, file: &str) -> bool {
        self.files.get(file).and_then(|e| e.meta.account.as_ref()).is_some_and(|a| a.id == me.id)
    }

    /// The files `me` published, most recently changed first.
    pub(super) fn mine(&self, me: &Account, open: &dyn Fn(&str) -> Option<OpenFile>) -> Vec<FileInfo> {
        let mut files: Vec<FileInfo> = self
            .files
            .iter()
            .filter(|(_, e)| e.meta.account.as_ref().is_some_and(|a| a.id == me.id))
            .map(|(id, e)| self.info(id, e, open(id)))
            .collect();
        files.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.name.cmp(&b.name)));
        files.truncate(MAX_MINE);
        files
    }

    /// A request on an account connection signed in as `me`.
    pub(super) fn as_account(&mut self, ip: IpAddr, me: &Account, req: Admin, open: &dyn Fn(&str) -> Option<OpenFile>) -> Handled {
        // What it changes, worked out before (a file moved out still counts where it was).
        let what = self.before_change(&req);
        let mail = self.mail_for(me, &req);
        let account = self.provision_for(me, &req);
        // A new organization made for someone: its id is known only once it is made.
        if let Admin::CreateOrgFor { name, owner } = &req {
            if !self.abuse.allow(ip, Action::Admin, self.clock()) {
                return AdminReply::Failed { reason: super::BUSY_ADMIN.into() }.into();
            }
            return match self.create_org_for(me, name, owner) {
                Ok(id) => {
                    self.provision(me, account);
                    self.send(me, mail);
                    if let Some(w) = what {
                        self.record(me, (w.0, id, w.2, w.3));
                    }
                    self.all_orgs(me).into()
                }
                Err(reason) => AdminReply::Failed { reason }.into(),
            };
        }
        let handled = self.as_account_inner(ip, me, req, open);
        if !matches!(handled.reply, AdminReply::Failed { .. }) {
            // The account first: the mail says where to choose its password.
            self.provision(me, account);
            self.send(me, mail);
        }
        if let Some(mut w) = what
            && !matches!(handled.reply, AdminReply::Failed { .. })
        {
            // A new organization's id is known only now.
            if let AdminReply::Org(d) = &handled.reply
                && w.1.is_empty()
            {
                w.1.clone_from(&d.info.id);
            }
            self.record(me, w);
        }
        handled
    }

    /// Send `mail` (worked out by [`Self::mail_for`]) from `me`.
    fn send(&mut self, me: &Account, mail: Option<(String, Notice)>) {
        let Some((to, notice)) = mail else { return };
        let now = self.clock();
        if let Some(m) = self.mailer.as_mut() {
            m.notify(me, &to, &notice, now);
        }
    }

    fn as_account_inner(&mut self, ip: IpAddr, me: &Account, req: Admin, open: &dyn Fn(&str) -> Option<OpenFile>) -> Handled {
        let failed = |reason: String| Handled::from(AdminReply::Failed { reason });
        let file = match &req {
            Admin::Publish { name, snapshot } => {
                if !self.abuse.allow(ip, Action::Publish, self.clock()) {
                    return failed("too many files published from your address lately: try again in an hour".into());
                }
                return match self.keep(name, snapshot, None, false, Some(me), &|_| Ok(())) {
                    Ok((file, edit, view, _)) => AdminReply::Published { file, edit, view }.into(),
                    Err(e) => {
                        log::info!("event=publish_refused ip={ip} account={} reason={e:?}", me.id);
                        failed(e)
                    }
                };
            }
            Admin::Mine => return AdminReply::Mine(self.mine(me, open)).into(),
            Admin::Orgs => return self.orgs_of(me).into(),
            Admin::CreateOrg { name } => {
                if !self.abuse.allow(ip, Action::Admin, self.clock()) {
                    return failed(super::BUSY_ADMIN.into());
                }
                return self.create_org(me, name).into();
            }
            Admin::AllOrgs => return self.all_orgs(me).into(),
            Admin::SetOrgOwner { org, email } => {
                let reply = self.set_org_owner(me, org, email);
                let revoked = self.recheck_org(org);
                return Handled { reply, revoked, removed: None, blocked: None };
            }
            Admin::OrgDetail { org } => return self.org_detail(me, org).into(),
            Admin::RenameOrg { org, name } => return self.rename_org(me, org, name).into(),
            Admin::Invite { org, email, role } => return self.invite(me, org, email, *role).into(),
            // Someone's role or membership changes what the organization's files let them do.
            Admin::SetRole { org, email, role } => {
                let reply = self.set_role(me, org, email, *role);
                let revoked = self.recheck_org(org);
                return Handled { reply, revoked, removed: None, blocked: None };
            }
            Admin::RemoveMember { org, email } => {
                let reply = self.remove_member(me, org, email);
                let revoked = self.recheck_org(org);
                return Handled { reply, revoked, removed: None, blocked: None };
            }
            Admin::DeleteOrg { org } => {
                let files = self.org_files(org);
                let reply = self.delete_org(me, org);
                if !matches!(reply, AdminReply::Done) {
                    return reply.into();
                }
                // Its files leave its projects, and their project links go.
                let mut revoked = Vec::new();
                for file in files {
                    revoked.extend(self.unplace(&file).into_iter().map(|l| (file.clone(), l)));
                }
                return Handled { reply, revoked, removed: None, blocked: None };
            }
            Admin::Projects { org } => return self.projects(me, org),
            Admin::CreateProject { org, name, access } => return self.create_project(me, org, name, *access),
            Admin::UpdateProject { org, project, name, access } => return self.update_project(me, org, project, name.as_deref(), *access),
            Admin::DeleteProject { org, project } => return self.delete_project(me, org, project),
            Admin::MoveFile { file, org, project } => return self.move_file(me, file, org, project),
            Admin::ProjectFiles { org, project } => return self.project_files(me, org, project, open),
            Admin::OpenProjectFile { file } => return self.open_project_file(me, file),
            Admin::FileSharing { file } => return self.sharing(me, file),
            Admin::ShareWith { file, email, access } => return self.share_with(me, file, email, *access),
            Admin::SetGeneralAccess { file, access } => return self.set_general(me, file, *access),
            Admin::OpenFile { file } => return self.open_file(me, file),
            Admin::SetThumbnail { file, png } => return self.set_thumbnail(me, file, png),
            Admin::Thumbnails { files } => return self.thumbnails(me, files),
            Admin::SharedWithMe => return self.shared_with(me, open),
            Admin::TransferFile { file, email } => return self.transfer(me, file, email),
            Admin::Audit { org } => return self.audit(me, org),
            Admin::Groups { org } => return self.groups(me, org),
            Admin::CreateGroup { org, name } => return self.create_group(me, org, name),
            Admin::SetGroupMembers { org, group, emails } => return self.set_group_members(me, org, group, emails),
            Admin::DeleteGroup { org, group } => return self.delete_group(me, org, group),
            Admin::ShareWithGroup { file, org, group, access } => return self.share_with_group(me, file, org, group, *access),
            Admin::OrgDesignSystem { org } => return self.org_design(me, org).into(),
            Admin::SetOrgDesignSystem { org, library, review, docs } => return self.set_org_design(me, org, docs, library.as_deref(), review).into(),
            Admin::OrgSkills { org } => return self.org_skills(me, org).into(),
            Admin::OrgSkill { org, skill } => return self.org_skill(me, org, skill).into(),
            Admin::UploadSkill { org, data, .. } => return self.upload_skill(me, org, data).into(),
            Admin::DeleteSkill { org, skill } => return self.delete_skill(me, org, skill).into(),
            Admin::OrgPolicy => return self.org_policy(me).into(),
            Admin::AdminOverview => return self.admin_overview(me).into(),
            Admin::AdminOrg { org } => return self.admin_org(me, org, open).into(),
            Admin::AdminAccounts => return self.admin_accounts(me).into(),
            Admin::Team => return self.team(open).into(),
            Admin::Owned { files } => return self.owned(files).into(),
            Admin::Links { file }
            | Admin::CreateLink { file, .. }
            | Admin::CreateExpiringLink { file, .. }
            | Admin::Revoke { file, .. }
            | Admin::Rename { file, .. }
            | Admin::Code { file, .. }
            | Admin::Remove { file } => file.clone(),
            _ => return failed("that needs the server key".into()),
        };
        if !self.account_owns(me, &file) {
            return failed("that file isn't yours: an account manages only the files it published".into());
        }
        <Self as figcraft_collab_net::hub::Backend>::admin(self, ip, req, open)
    }
}
