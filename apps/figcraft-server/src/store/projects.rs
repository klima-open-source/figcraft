//! Projects (step 3 of accounts): an organization's files, grouped. A project belongs to one
//! organization and says what its members may do with its files (`access`: edit, comment, view or
//! nothing); its owners and admins always edit. Guests see no projects (files are shared with them
//! one by one, later).
//!
//! A file goes into a project when the account that owns it (a member of the organization, not a
//! guest) or one of the organization's admins moves it there; it leaves the same way, or when the
//! project is deleted. Members open a project's file with their personal link, for the most they
//! may do with it ([`super::sharing`]). When the file leaves the project or the project's access
//! changes, everyone's personal links to it are checked again: those who lost access are
//! disconnected. (Project links from before personal links are revoked then too.)

use figcraft_collab::message::{Access, Account, AdminReply, FileInfo, ProjectInfo, Role};
use figcraft_collab_net::hub::{Handled, OpenFile};
use serde::{Deserialize, Serialize};

use super::orgs::Org;
use super::{LINKS, Store, now, token, write_json};

/// Most projects in one organization.
pub const MAX_PROJECTS: usize = 500;

/// A project as kept (in its organization, `orgs.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Project {
    pub id: String,
    pub name: String,
    /// What the organization's members (not guests) may do with its files; `None`: nothing.
    pub access: Option<Access>,
    pub created: u64,
    /// Who made it (an account id): they manage it too.
    pub by: String,
}

/// Where a file is (`meta.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct InProject {
    pub org: String,
    pub project: String,
}

fn failed(reason: impl Into<String>) -> Handled {
    AdminReply::Failed { reason: reason.into() }.into()
}

fn clean(name: &str) -> Result<String, String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(100).collect();
    if n.is_empty() { Err("a project needs a name".into()) } else { Ok(n) }
}

impl Project {
    fn info(&self, org: &str, files: u32, yours: Option<Access>) -> ProjectInfo {
        ProjectInfo { id: self.id.clone(), org: org.to_string(), name: self.name.clone(), access: self.access, yours, files, created: self.created }
    }
}

/// What someone with `role` may do with the files of `p`.
pub(super) fn access_of(role: Role, p: &Project) -> Option<Access> {
    match role {
        Role::Owner | Role::Admin => Some(Access::Edit),
        Role::Member => p.access,
        Role::Guest => None,
    }
}

impl Store {
    fn org_of(&self, org: &str) -> Result<&Org, String> {
        self.orgs.iter().find(|o| o.id == org).ok_or_else(|| "there's no such organization here (it may have been deleted)".to_string())
    }

    /// `me`'s role in `org` and the project `project` of it.
    fn project_for(&self, me: &Account, org: &str, project: &str) -> Result<(Role, Project), String> {
        let role = self.role_in(me, org)?;
        let p = self.org_of(org)?.projects.iter().find(|p| p.id == project).cloned().ok_or("there's no such project (it may have been deleted)")?;
        Ok((role, p))
    }

    fn files_in(&self, org: &str, project: &str) -> Vec<String> {
        self.files
            .iter()
            .filter(|(_, e)| e.meta.project.as_ref().is_some_and(|p| p.org == org && p.project == project))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The projects of `org` that `me` sees, by name.
    pub(super) fn projects(&self, me: &Account, org: &str) -> Handled {
        let role = match self.role_in(me, org) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        if role == Role::Guest {
            return AdminReply::Projects(Vec::new()).into();
        }
        let Ok(o) = self.org_of(org) else { return failed("there's no such organization here") };
        let mut list: Vec<ProjectInfo> =
            o.projects.iter().map(|p| p.info(org, u32::try_from(self.files_in(org, &p.id).len()).unwrap_or(u32::MAX), access_of(role, p))).collect();
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        AdminReply::Projects(list).into()
    }

    pub(super) fn create_project(&mut self, me: &Account, org: &str, name: &str, access: Option<Access>) -> Handled {
        match self.role_in(me, org) {
            Ok(Role::Guest) => return failed("guests don't make projects"),
            Ok(_) => {}
            Err(e) => return failed(e),
        }
        let name = match clean(name) {
            Ok(n) => n,
            Err(e) => return failed(e),
        };
        let id = match token::file_id() {
            Ok(id) => id,
            Err(e) => return failed(e),
        };
        let p = Project { id: id.clone(), name, access, created: now(), by: me.id.clone() };
        let made = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            if o.projects.len() >= MAX_PROJECTS {
                return Err(format!("an organization has at most {MAX_PROJECTS} projects"));
            }
            o.projects.push(p);
            Ok(())
        });
        match made {
            Ok(()) => {
                log::info!("event=project_created org={org} project={id} account={}", me.id);
                self.projects(me, org)
            }
            Err(e) => failed(e),
        }
    }

    /// Whether `me` manages project `p` of an organization where their role is `role`: its admins
    /// and owners, and whoever made it.
    fn manages(me: &Account, role: Role, p: &Project) -> bool {
        matches!(role, Role::Owner | Role::Admin) || (role != Role::Guest && p.by == me.id)
    }

    /// Rename `project` or change what members may do with its files. A change of access revokes
    /// its files' project links (people open them again with the new access).
    pub(super) fn update_project(&mut self, me: &Account, org: &str, project: &str, name: Option<&str>, access: Option<Option<Access>>) -> Handled {
        let (role, p) = match self.project_for(me, org, project) {
            Ok(x) => x,
            Err(e) => return failed(e),
        };
        if !Self::manages(me, role, &p) {
            return failed("only the organization's owners and admins, or whoever made the project, change it");
        }
        let name = match name.map(clean).transpose() {
            Ok(n) => n,
            Err(e) => return failed(e),
        };
        let changed = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            let p = o.projects.iter_mut().find(|p| p.id == project).ok_or("there's no such project")?;
            if let Some(n) = name {
                p.name = n;
            }
            if let Some(a) = access {
                p.access = a;
            }
            Ok(())
        });
        if let Err(e) = changed {
            return failed(e);
        }
        let mut revoked = Vec::new();
        if access.is_some_and(|a| a != p.access) {
            let files = self.files_in(org, project);
            for file in &files {
                revoked.extend(self.drop_project_links(file).into_iter().map(|l| (file.clone(), l)));
            }
            revoked.extend(self.recheck(&files));
        }
        let mut h = self.projects(me, org);
        h.revoked = revoked;
        h
    }

    /// Delete `project`: its files leave it (they stay their owners'), their project links go.
    pub(super) fn delete_project(&mut self, me: &Account, org: &str, project: &str) -> Handled {
        let (role, p) = match self.project_for(me, org, project) {
            Ok(x) => x,
            Err(e) => return failed(e),
        };
        if !Self::manages(me, role, &p) {
            return failed("only the organization's owners and admins, or whoever made the project, delete it");
        }
        let mut revoked = Vec::new();
        for file in self.files_in(org, project) {
            match self.place(&file, None) {
                Ok(gone) => revoked.extend(gone.into_iter().map(|l| (file.clone(), l))),
                Err(e) => return failed(e),
            }
        }
        if let Err(e) = self.change_orgs(|orgs| {
            orgs.iter_mut().filter(|o| o.id == org).for_each(|o| o.projects.retain(|p| p.id != project));
            Ok(())
        }) {
            return failed(e);
        }
        log::info!("event=project_deleted org={org} project={project} account={}", me.id);
        let mut h = self.projects(me, org);
        h.revoked = revoked;
        h
    }

    /// The files in `org`'s projects.
    pub(super) fn org_files(&self, org: &str) -> Vec<String> {
        self.files.iter().filter(|(_, e)| e.meta.project.as_ref().is_some_and(|p| p.org == org)).map(|(id, _)| id.clone()).collect()
    }

    /// Take `file` out of its project (its organization is gone): the project links revoked.
    pub(super) fn unplace(&mut self, file: &str) -> Vec<String> {
        self.place(file, None).unwrap_or_else(|e| {
            log::error!("file {file}: {e}");
            Vec::new()
        })
    }

    /// Put `file` in a project (`None`: out of any); the ids of the project links revoked.
    fn place(&mut self, file: &str, to: Option<InProject>) -> Result<Vec<String>, String> {
        let path = self.dir(file).join(super::META);
        let entry = self.files.get_mut(file).ok_or("this file isn't on the server (it may have been removed)")?;
        let before = entry.meta.project.clone();
        entry.meta.project = to;
        if let Err(e) = write_json(&path, &entry.meta) {
            entry.meta.project = before;
            return Err(format!("couldn't move the file: {e}"));
        }
        let mut gone = self.drop_project_links(file);
        gone.extend(self.recheck(&[file.to_string()]).into_iter().map(|(_, l)| l));
        Ok(gone)
    }

    /// Move `file` into `project` of `org` (an empty `project`: out of its project). Its owner moves
    /// it into a project of an organization they are a member of; an organization's admins move
    /// any file in or out of its projects.
    pub(super) fn move_file(&mut self, me: &Account, file: &str, org: &str, project: &str) -> Handled {
        let Some(entry) = self.files.get(file) else { return failed("this file isn't on the server (it may have been removed)") };
        let owns = entry.meta.account.as_ref().is_some_and(|a| a.id == me.id);
        let admin_of = |store: &Store, o: &str| matches!(store.role_in(me, o), Ok(Role::Owner | Role::Admin));
        // Taking it out of where it is now.
        if let Some(now_in) = entry.meta.project.clone()
            && !owns
            && !admin_of(self, &now_in.org)
        {
            return failed("only the file's owner or the organization's admins move it out of its project");
        }
        let to = if project.is_empty() {
            None
        } else {
            match self.project_for(me, org, project) {
                Ok((Role::Guest, _)) => return failed("guests don't put files in projects"),
                Ok((role, _)) if !owns && !matches!(role, Role::Owner | Role::Admin) => {
                    return failed("only the file's owner or the organization's admins put it in a project");
                }
                Ok(_) => Some(InProject { org: org.to_string(), project: project.to_string() }),
                Err(e) => return failed(e),
            }
        };
        if !owns && to.is_none() && entry.meta.project.is_none() {
            return failed("that file isn't yours");
        }
        match self.place(file, to) {
            Ok(gone) => {
                log::info!("event=file_moved file={file} project={project} account={}", me.id);
                Handled { reply: AdminReply::Done, revoked: gone.into_iter().map(|l| (file.to_string(), l)).collect(), removed: None, blocked: None }
            }
            Err(e) => failed(e),
        }
    }

    /// The files of `project` (for those who see it).
    pub(super) fn project_files(&self, me: &Account, org: &str, project: &str, open: &dyn Fn(&str) -> Option<OpenFile>) -> Handled {
        match self.project_for(me, org, project) {
            Ok((role, p)) if access_of(role, &p).is_none() && !Self::manages(me, role, &p) => failed("you can't open this project's files"),
            Ok(_) => {
                let mut files: Vec<FileInfo> =
                    self.files_in(org, project).iter().filter_map(|id| self.files.get(id).map(|e| self.info(id, e, open(id)))).collect();
                files.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.name.cmp(&b.name)));
                AdminReply::Files(files).into()
            }
            Err(e) => failed(e),
        }
    }

    /// The link `me` opens a project's `file` with: their personal link, for the most they may do
    /// with it ([`super::sharing`]; the project gives members its access).
    pub(super) fn open_project_file(&mut self, me: &Account, file: &str) -> Handled {
        self.open_file(me, file)
    }

    /// Revoke `file`'s project links: their ids (whoever joined with them is disconnected).
    pub(super) fn drop_project_links(&mut self, file: &str) -> Vec<String> {
        let path = self.dir(file).join(LINKS);
        let Some(entry) = self.files.get_mut(file) else { return Vec::new() };
        let gone: Vec<String> = entry.links.iter().filter(|l| l.project.is_some()).map(|l| l.id.clone()).collect();
        if gone.is_empty() {
            return gone;
        }
        let before = entry.links.clone();
        entry.links.retain(|l| l.project.is_none());
        if let Err(e) = write_json(&path, &entry.links) {
            log::error!("file {file}: its project links couldn't be revoked: {e}");
            entry.links = before;
            return Vec::new();
        }
        gone
    }
}
