//! Sharing a file with people (step 4 of accounts). Besides its share links, a file owned by an
//! account has:
//! - **people**: email addresses with what each may do (edit, comment, view), set by its owner and
//!   its editors. An address is matched as an invitation is ([`super::orgs`]): the first time that
//!   person opens the file, the grant is tied to their account.
//! - **general access**: restricted (only the people above, its project and its owner), or anyone
//!   signed in to this server with an access level (the server takes accounts only from its
//!   identity provider, so: anyone in the company).
//!
//! What someone may do with a file is the most any of these gives them: owning it (edit), a grant,
//! its project ([`super::projects`]), the general access. They open it with a **personal link**:
//! one per person per file, made for the access they have now, its token kept so it can be handed
//! out again. After any change that may take access away (a grant removed or lowered, the general
//! access, the file's project or the project's access, someone's role or membership in the
//! organization), every personal link of the affected files is checked again: a link whose person
//! no longer has that access is revoked, and whoever joined with it is disconnected (they open the
//! file again with what they have now, if anything).

use figcraft_collab::message::{Access, Account, AdminReply, FileGrant, FileInfo, FileSharing, NewLink};
use figcraft_collab_net::hub::{Handled, OpenFile};
use serde::{Deserialize, Serialize};

use super::{LINKS, META, Store, TeamToken, new_link, now, write_json};

/// Most people one file is shared with.
pub const MAX_PEOPLE: usize = 500;

/// Someone a file is shared with (`meta.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Grant {
    /// Their account's id; empty until they first open the file.
    #[serde(default)]
    pub id: String,
    /// Their email address, in lower case.
    pub email: String,
    #[serde(default)]
    pub name: String,
    pub access: Access,
    pub added: u64,
    #[serde(default)]
    pub by: String,
    /// Shared with a group of an organization instead of a person ([`super::groups`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<super::groups::GroupRef>,
}

impl Grant {
    fn is(&self, who: &Account) -> bool {
        if self.group.is_some() {
            false
        } else if self.id.is_empty() {
            !who.email.is_empty() && self.email == who.email.to_lowercase()
        } else {
            self.id == who.id
        }
    }
}

/// Whose a personal link is (`links.json`): the account, its email address when the link was made,
/// and the token, kept so the link can be handed to them again.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Personal {
    pub account: String,
    #[serde(default)]
    pub email: String,
    pub token: TeamToken,
}

impl std::fmt::Debug for Personal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Personal").field("account", &self.account).finish_non_exhaustive()
    }
}

fn failed(reason: impl Into<String>) -> Handled {
    AdminReply::Failed { reason: reason.into() }.into()
}

fn clean_email(email: &str) -> Result<String, String> {
    let e = email.trim().to_lowercase();
    let ok = e.len() <= 254
        && !e.chars().any(|c| c.is_whitespace() || c.is_control())
        && e.split('@').count() == 2
        && !e.starts_with('@')
        && !e.ends_with('@');
    if ok { Ok(e) } else { Err(format!("{} isn't an email address", email.trim())) }
}

/// The more of two accesses (edit > comment > view).
fn most(a: Option<Access>, b: Option<Access>) -> Option<Access> {
    let rank = |x: Option<Access>| match x {
        Some(Access::Edit) => 3,
        Some(Access::Comment) => 2,
        Some(Access::View) => 1,
        None => 0,
    };
    if rank(b) > rank(a) { b } else { a }
}

impl Store {
    /// What `who` may do with `file`, from every source (see the module docs).
    pub(super) fn access_to(&self, who: &Account, file: &str) -> Option<Access> {
        let e = self.files.get(file)?;
        if e.meta.account.as_ref().is_some_and(|a| a.id == who.id) {
            return Some(Access::Edit);
        }
        let mut best = e.meta.people.iter().find(|g| g.is(who)).map(|g| g.access);
        for g in e.meta.people.iter().filter(|g| g.group.as_ref().is_some_and(|r| self.in_group(who, r))) {
            best = most(best, Some(g.access));
        }
        best = most(best, e.meta.general);
        if let Some(at) = &e.meta.project
            && let Ok(role) = self.role_in(who, &at.org)
            && let Some(p) = self.orgs.iter().find(|o| o.id == at.org).and_then(|o| o.projects.iter().find(|p| p.id == at.project))
        {
            best = most(best, super::projects::access_of(role, p));
        }
        best
    }

    /// Whether `who` may change who `file` is shared with: its owner and its editors.
    fn may_share(&self, who: &Account, file: &str) -> bool {
        self.access_to(who, file) == Some(Access::Edit)
    }

    /// Who `file` is shared with, as `who` sees it (anyone who may open it).
    pub(super) fn sharing(&self, who: &Account, file: &str) -> Handled {
        let Some(e) = self.files.get(file) else { return failed("this file isn't on the server (it may have been removed)") };
        let yours = self.access_to(who, file);
        if yours.is_none() {
            return failed("you can't open this file: ask its owner to share it with you");
        }
        let people = e
            .meta
            .people
            .iter()
            .map(|g| match &g.group {
                Some(r) => FileGrant {
                    email: self.group_name(r),
                    group: format!("{}/{}", r.org, r.id),
                    name: String::new(),
                    access: g.access,
                    pending: false,
                    added: g.added,
                },
                None => FileGrant {
                    email: g.email.clone(),
                    group: String::new(),
                    name: g.name.clone(),
                    access: g.access,
                    pending: g.id.is_empty(),
                    added: g.added,
                },
            })
            .collect();
        let owner = e.meta.account.as_ref().map(|a| a.email.clone()).unwrap_or_default();
        let s = FileSharing {
            file: file.to_string(),
            name: e.meta.name.clone(),
            owner,
            general: e.meta.general,
            people,
            yours,
            can_share: self.may_share(who, file),
        };
        AdminReply::Sharing(Box::new(s)).into()
    }

    /// Write `file`'s description after `f` changed it (back as it was when it can't be written).
    pub(super) fn change_meta(&mut self, file: &str, f: impl FnOnce(&mut super::Meta) -> Result<(), String>) -> Result<(), String> {
        let path = self.dir(file).join(META);
        let e = self.files.get_mut(file).ok_or("this file isn't on the server (it may have been removed)")?;
        let before = e.meta.clone();
        f(&mut e.meta)?;
        if let Err(err) = write_json(&path, &e.meta) {
            e.meta = before;
            return Err(format!("couldn't keep the change: {err}"));
        }
        Ok(())
    }

    /// Share `file` with `email` (`access` `None`: stop sharing it with them).
    pub(super) fn share_with(&mut self, who: &Account, file: &str, email: &str, access: Option<Access>) -> Handled {
        if !self.files.contains_key(file) {
            return failed("this file isn't on the server (it may have been removed)");
        }
        if !self.may_share(who, file) {
            return failed("only the file's owner and its editors share it");
        }
        let email = match clean_email(email) {
            Ok(e) => e,
            Err(e) => return failed(e),
        };
        let by = who.id.clone();
        let owner = self.files.get(file).and_then(|e| e.meta.account.as_ref().map(|a| a.email.to_lowercase()));
        if owner.as_deref() == Some(email.as_str()) {
            return failed("that's the file's owner: they always edit it");
        }
        let changed = self.change_meta(file, |m| {
            match (m.people.iter().position(|g| g.group.is_none() && g.email == email), access) {
                (Some(i), None) => {
                    m.people.remove(i);
                }
                (Some(i), Some(a)) => m.people[i].access = a,
                (None, None) => return Err(format!("the file isn't shared with {email}")),
                (None, Some(_)) if m.people.len() >= MAX_PEOPLE => return Err(format!("a file is shared with at most {MAX_PEOPLE} people")),
                (None, Some(a)) => {
                    m.people.push(Grant { id: String::new(), email: email.clone(), name: String::new(), access: a, added: now(), by, group: None });
                }
            }
            Ok(())
        });
        if let Err(e) = changed {
            return failed(e);
        }
        log::info!("event=file_shared file={file} account={} access={}", who.id, access.map_or("none", Access::id));
        let revoked = self.recheck(&[file.to_string()]);
        let mut h = self.sharing(who, file);
        h.revoked = revoked;
        h
    }

    /// Set `file`'s general access: `None` restricted, else anyone signed in here with `access`.
    pub(super) fn set_general(&mut self, who: &Account, file: &str, access: Option<Access>) -> Handled {
        if !self.files.contains_key(file) {
            return failed("this file isn't on the server (it may have been removed)");
        }
        if !self.may_share(who, file) {
            return failed("only the file's owner and its editors change who gets in");
        }
        if let Err(e) = self.change_meta(file, |m| {
            m.general = access;
            Ok(())
        }) {
            return failed(e);
        }
        let revoked = self.recheck(&[file.to_string()]);
        let mut h = self.sharing(who, file);
        h.revoked = revoked;
        h
    }

    /// The personal link `who` opens `file` with, for the access they have now. A grant to their
    /// address is tied to their account from now on.
    pub(super) fn open_file(&mut self, who: &Account, file: &str) -> Handled {
        let Some(access) = self.access_to(who, file) else {
            return failed("you can't open this file: ask its owner to share it with you");
        };
        let mine = self.files.get(file).is_some_and(|e| e.meta.people.iter().any(|g| g.id.is_empty() && g.is(who)));
        if mine {
            let (id, name) = (who.id.clone(), who.name.clone());
            let email = who.email.to_lowercase();
            let _ = self.change_meta(file, |m| {
                for g in m.people.iter_mut().filter(|g| g.id.is_empty() && g.email == email) {
                    g.id.clone_from(&id);
                    g.name.clone_from(&name);
                }
                Ok(())
            });
        }
        match self.personal_link(who, file, access) {
            Ok(link) => AdminReply::Link(link).into(),
            Err(e) => failed(e),
        }
    }

    /// `who`'s personal link to `file` with `access`: the one they have, or a new one (an older one
    /// with another access is revoked first; nobody is in the file with it then but them).
    fn personal_link(&mut self, who: &Account, file: &str, access: Access) -> Result<NewLink, String> {
        let max = self.cfg.max_links;
        let path = self.dir(file).join(LINKS);
        let entry = self.files.get_mut(file).ok_or("this file isn't on the server")?;
        if let Some(l) = entry.links.iter().find(|l| l.person.as_ref().is_some_and(|p| p.account == who.id) && l.access == access) {
            let token = l.person.as_ref().map(|p| p.token.0.clone()).unwrap_or_default();
            return Ok(NewLink { link: l.info(file), token });
        }
        let before = entry.links.clone();
        entry.links.retain(|l| !l.person.as_ref().is_some_and(|p| p.account == who.id));
        if entry.links.len() >= max {
            entry.links = before;
            return Err(format!("this file has {max} links, the most it may: its owner must revoke some"));
        }
        let (mut link, token) = new_link(access, &format!("Personal ({})", access.id()), now())?;
        link.person = Some(Personal { account: who.id.clone(), email: who.email.to_lowercase(), token: TeamToken(token.clone()) });
        entry.links.push(link.clone());
        if let Err(e) = write_json(&path, &entry.links) {
            entry.links = before;
            return Err(format!("couldn't keep the link: {e}"));
        }
        Ok(NewLink { link: link.info(file), token })
    }

    /// Check the personal links of `files` again: those whose person no longer has their access are
    /// revoked. The `(file, link)` pairs revoked, for the hub to disconnect.
    pub(super) fn recheck(&mut self, files: &[String]) -> Vec<(String, String)> {
        let mut revoked = Vec::new();
        for file in files {
            let Some(e) = self.files.get(file) else { continue };
            let stale: Vec<String> = e
                .links
                .iter()
                .filter_map(|l| {
                    let p = l.person.as_ref()?;
                    let who = Account { id: p.account.clone(), email: p.email.clone(), name: String::new() };
                    (self.access_to(&who, file) != Some(l.access)).then(|| l.id.clone())
                })
                .collect();
            if stale.is_empty() {
                continue;
            }
            let path = self.dir(file).join(LINKS);
            let Some(e) = self.files.get_mut(file) else { continue };
            let before = e.links.clone();
            e.links.retain(|l| !stale.contains(&l.id));
            if let Err(err) = write_json(&path, &e.links) {
                log::error!("file {file}: its personal links couldn't be revoked: {err}");
                e.links = before;
                continue;
            }
            log::info!("event=access_revoked file={file} links={}", stale.len());
            revoked.extend(stale.into_iter().map(|l| (file.clone(), l)));
        }
        revoked
    }

    /// The account signed in with `email` that this server has seen (in an organization, a file it
    /// owns, or a file shared with it that it opened).
    fn known_account(&self, email: &str) -> Option<(String, String)> {
        let email = email.trim().to_lowercase();
        let members = self.orgs.iter().flat_map(|o| o.members.iter()).filter(|m| !m.id.is_empty() && m.email == email).map(|m| m.id.clone());
        let owners = self.files.values().filter_map(|e| e.meta.account.as_ref()).filter(|a| a.email.to_lowercase() == email).map(|a| a.id.clone());
        let grants = self
            .files
            .values()
            .flat_map(|e| e.meta.people.iter())
            .filter(|g| g.group.is_none() && !g.id.is_empty() && g.email == email)
            .map(|g| g.id.clone());
        members.chain(owners).chain(grants).next().map(|id| (id, email))
    }

    /// Give `file` to the account signed in with `email` (its owner only). The old owner keeps
    /// editing it; the new one's own grant, if any, goes (they own it now).
    pub(super) fn transfer(&mut self, me: &Account, file: &str, email: &str) -> Handled {
        let Some(e) = self.files.get(file) else { return failed("this file isn't on the server (it may have been removed)") };
        if !e.meta.account.as_ref().is_some_and(|a| a.id == me.id) {
            return failed("only the file's owner gives it to someone else");
        }
        let Some((id, email)) = self.known_account(email) else {
            return failed(format!("{} hasn't signed in to this server yet: ask them to sign in once, then try again", email.trim()));
        };
        if id == me.id {
            return failed("the file is yours already");
        }
        let (old_id, old_email, old_name) = (me.id.clone(), me.email.to_lowercase(), me.name.clone());
        let changed = self.change_meta(file, |m| {
            m.account = Some(super::AccountOwner { id: id.clone(), email: email.clone() });
            m.people.retain(|g| g.group.is_some() || (g.id != id && g.email != email) && g.id != old_id && g.email != old_email);
            m.people.push(Grant {
                id: old_id.clone(),
                email: old_email,
                name: old_name,
                access: Access::Edit,
                added: now(),
                by: old_id,
                group: None,
            });
            Ok(())
        });
        if let Err(e) = changed {
            return failed(e);
        }
        log::info!("event=file_transferred file={file} from={} to={id}", me.id);
        let revoked = self.recheck(&[file.to_string()]);
        Handled { reply: AdminReply::Done, revoked, removed: None, blocked: None }
    }

    /// Every file that may give someone access through an organization (its projects' files).
    pub(super) fn recheck_org(&mut self, org: &str) -> Vec<(String, String)> {
        let files = self.org_files(org);
        self.recheck(&files)
    }

    /// The files shared with `who` (not theirs), most recently changed first.
    pub(super) fn shared_with(&self, who: &Account, open: &dyn Fn(&str) -> Option<OpenFile>) -> Handled {
        let mut files: Vec<FileInfo> = self
            .files
            .iter()
            .filter(|(_, e)| {
                let shared = e.meta.people.iter().any(|g| g.is(who) || g.group.as_ref().is_some_and(|r| self.in_group(who, r)));
                shared && !e.meta.account.as_ref().is_some_and(|a| a.id == who.id)
            })
            .map(|(id, e)| self.info(id, e, open(id)))
            .collect();
        files.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.name.cmp(&b.name)));
        AdminReply::Files(files).into()
    }
}
