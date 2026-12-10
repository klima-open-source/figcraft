//! An organization's frontends: the code bases its designs are built in, each with its stack, its
//! repository, the skill an agent follows to implement a design there (Markdown) and its component
//! mappings (`figcraft.connect.json`). Its members read them, so their agents implement for the
//! frontend they pick; its owners and admins add, change and remove them.

use figcraft_collab::message::{Account, AdminReply, Frontend, MAX_FRONTEND_MAPPINGS, MAX_FRONTEND_SKILL, MAX_FRONTENDS, OrgFrontends, Role};
use serde_json::Value;

use super::{Store, token};

fn failed(reason: impl Into<String>) -> AdminReply {
    AdminReply::Failed { reason: reason.into() }
}

/// One line of at most `max` characters, without control characters.
fn line(s: &str, max: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Mappings a frontend may keep: empty, or a connect file (`{version: 1, links: [...]}`) whose
/// links name a component, a language, a code name and a template. The templates are checked
/// against the design's components when the app imports them.
fn check_mappings(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Ok(());
    }
    if text.len() > MAX_FRONTEND_MAPPINGS {
        return Err(format!("the component mappings are {} KiB; a frontend keeps at most {} KiB", text.len() >> 10, MAX_FRONTEND_MAPPINGS >> 10));
    }
    let v: Value = serde_json::from_str(text).map_err(|e| format!("the component mappings aren't JSON: {e}"))?;
    if v.get("version").is_some_and(|x| x.as_u64() != Some(1)) {
        return Err("the component mappings are a connect file of version 1".into());
    }
    let links = v.get("links").and_then(Value::as_array).ok_or("the component mappings are a connect file: {\"version\": 1, \"links\": [...]}")?;
    for (i, l) in links.iter().enumerate() {
        let ok = ["component", "language", "name", "template"].iter().all(|k| l.get(*k).is_some_and(Value::is_string));
        if !ok {
            return Err(format!("component mapping {}: needs component, language, name and template", i + 1));
        }
    }
    Ok(())
}

/// `f` as kept: trimmed and checked.
fn clean(f: &Frontend) -> Result<Frontend, String> {
    let name = line(&f.name, 100);
    if name.is_empty() {
        return Err("a frontend needs a name".into());
    }
    let repo = line(&f.repo, 500);
    if !repo.is_empty() && !(repo.starts_with("https://") || repo.starts_with("git@") || repo.starts_with("ssh://")) {
        return Err("a frontend's repository is an https://, ssh:// or git@ address".into());
    }
    if f.skill.chars().count() > MAX_FRONTEND_SKILL {
        return Err(format!("a frontend's skill holds at most {MAX_FRONTEND_SKILL} characters"));
    }
    check_mappings(&f.mappings)?;
    Ok(Frontend {
        id: f.id.trim().to_string(),
        name,
        stack: line(&f.stack, 200),
        repo,
        skill: f.skill.trim().to_string(),
        mappings: f.mappings.trim().to_string(),
    })
}

impl Store {
    /// `org`'s frontends as `me` (a member) sees them, by name.
    pub(super) fn frontends(&self, me: &Account, org: &str) -> AdminReply {
        let role = match self.role_in(me, org) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        let Some(o) = self.orgs.iter().find(|o| o.id == org) else { return failed("there's no such organization here") };
        let mut frontends = o.frontends.clone();
        frontends.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        AdminReply::Frontends(Box::new(OrgFrontends { org: org.to_string(), frontends, editable: matches!(role, Role::Owner | Role::Admin) }))
    }

    fn may_change_frontends(&self, me: &Account, org: &str) -> Result<(), String> {
        match self.role_in(me, org)? {
            Role::Owner | Role::Admin => Ok(()),
            _ => Err("only the organization's owners and admins change its frontends".into()),
        }
    }

    /// Add `frontend` to `org` (its id empty) or change the one of its id.
    pub(super) fn save_frontend(&mut self, me: &Account, org: &str, frontend: &Frontend) -> AdminReply {
        if let Err(e) = self.may_change_frontends(me, org) {
            return failed(e);
        }
        let mut f = match clean(frontend) {
            Ok(f) => f,
            Err(e) => return failed(e),
        };
        if f.id.is_empty() {
            f.id = match token::file_id() {
                Ok(id) => id,
                Err(e) => return failed(e),
            };
        }
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            if o.frontends.iter().any(|x| x.id != f.id && x.name.eq_ignore_ascii_case(&f.name)) {
                return Err(format!("the organization has a frontend named {} already", f.name));
            }
            match o.frontends.iter_mut().find(|x| x.id == f.id) {
                Some(x) => *x = f,
                None if frontend.id.trim().is_empty() => {
                    if o.frontends.len() >= MAX_FRONTENDS {
                        return Err(format!("an organization keeps at most {MAX_FRONTENDS} frontends"));
                    }
                    o.frontends.push(f);
                }
                None => return Err("there's no such frontend (it may have been removed)".into()),
            }
            Ok(())
        });
        match done {
            Ok(()) => {
                log::info!("event=org_frontend_saved org={org} account={}", me.id);
                self.frontends(me, org)
            }
            Err(e) => failed(e),
        }
    }

    /// Remove `org`'s frontend `id`.
    pub(super) fn delete_frontend(&mut self, me: &Account, org: &str, id: &str) -> AdminReply {
        if let Err(e) = self.may_change_frontends(me, org) {
            return failed(e);
        }
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            let before = o.frontends.len();
            o.frontends.retain(|f| f.id != id);
            if o.frontends.len() == before { Err("there's no such frontend (it may have been removed)".to_string()) } else { Ok(()) }
        });
        match done {
            Ok(()) => self.frontends(me, org),
            Err(e) => failed(e),
        }
    }
}
