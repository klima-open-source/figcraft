//! An organization's skills: instructions its members' agents follow (how to implement a design in
//! one of its frontends, how it writes copy…), uploaded as `.skill` packages. The server reads each
//! package itself ([`figcraft_format::skill`]), so a client can't slip past its limits. The list
//! (names, descriptions, file paths) is kept with the organization in `orgs.json`; each skill's
//! instructions and files in `org-skills/<org>/<skill>.json`. Its members read them; its owners and
//! admins upload and remove them.

use base64::Engine as _;
use figcraft_collab::message::{Account, AdminReply, MAX_ORG_SKILLS, MAX_SKILL_UPLOAD, OrgSkills, Role, SkillFile, SkillInfo, SkillPackage};
use serde::{Deserialize, Serialize};

use super::{Store, now, token, write_json};

/// The folder the skills' contents are in, under the data directory.
pub(super) const SKILLS_DIR: &str = "org-skills";

/// A skill as the organization lists it (its contents are in its own file).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Kept {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub mappings: bool,
    #[serde(default)]
    pub skipped: Vec<String>,
    pub by: String,
    pub uploaded: u64,
}

/// A skill's contents, in its own file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Contents {
    instructions: String,
    files: Vec<SkillFile>,
    #[serde(default)]
    mappings: String,
}

fn failed(reason: impl Into<String>) -> AdminReply {
    AdminReply::Failed { reason: reason.into() }
}

impl Kept {
    pub(super) fn info(&self, instructions: String) -> SkillInfo {
        SkillInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            instructions,
            files: self.files.clone(),
            mappings: self.mappings,
            skipped: self.skipped.clone(),
            by: self.by.clone(),
            uploaded: self.uploaded,
        }
    }
}

impl Store {
    fn skill_path(&self, org: &str, id: &str) -> std::path::PathBuf {
        self.root.join(SKILLS_DIR).join(org).join(format!("{id}.json"))
    }

    fn skill_contents(&self, org: &str, id: &str) -> Contents {
        match std::fs::read(self.skill_path(org, id)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(e) => {
                log::warn!("organizations: skill {id} of {org} can't be read: {e}");
                Contents::default()
            }
        }
    }

    /// The instructions of `org`'s skill `id` (empty when they can't be read).
    pub(super) fn skill_instructions(&self, org: &str, id: &str) -> String {
        self.skill_contents(org, id).instructions
    }

    /// `org`'s skills as `me` (a member) sees them, by name, each with its instructions.
    pub(super) fn org_skills(&self, me: &Account, org: &str) -> AdminReply {
        let role = match self.role_in(me, org) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        let Some(o) = self.orgs.iter().find(|o| o.id == org) else { return failed("there's no such organization here") };
        let mut skills: Vec<SkillInfo> = o.skills.iter().map(|k| k.info(self.skill_contents(org, &k.id).instructions)).collect();
        skills.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        AdminReply::OrgSkills(Box::new(OrgSkills { org: org.to_string(), skills, editable: matches!(role, Role::Owner | Role::Admin) }))
    }

    /// The skill `key` (its id or name) of `org`.
    fn find_skill(&self, org: &str, key: &str) -> Result<Kept, String> {
        let o = self.orgs.iter().find(|o| o.id == org).ok_or("there's no such organization here")?;
        let key = key.trim();
        o.skills
            .iter()
            .find(|k| k.id == key || k.name.eq_ignore_ascii_case(key))
            .cloned()
            .ok_or_else(|| format!("the organization has no skill `{key}`"))
    }

    /// One of `org`'s skills with its files (its members).
    pub(super) fn org_skill(&self, me: &Account, org: &str, key: &str) -> AdminReply {
        if let Err(e) = self.role_in(me, org) {
            return failed(e);
        }
        let kept = match self.find_skill(org, key) {
            Ok(k) => k,
            Err(e) => return failed(e),
        };
        let c = self.skill_contents(org, &kept.id);
        AdminReply::OrgSkill(Box::new(SkillPackage { org: org.to_string(), info: kept.info(c.instructions), files: c.files, mappings: c.mappings }))
    }

    fn may_change_skills(&self, me: &Account, org: &str) -> Result<(), String> {
        match self.role_in(me, org)? {
            Role::Owner | Role::Admin => Ok(()),
            _ => Err("only the organization's owners and admins change its skills".into()),
        }
    }

    /// Add the skill in `data` (a `.skill` file or a `SKILL.md`, in base64) to `org`, replacing the
    /// one of the same name.
    pub(super) fn upload_skill(&mut self, me: &Account, org: &str, data: &str) -> AdminReply {
        if let Err(e) = self.may_change_skills(me, org) {
            return failed(e);
        }
        // Base64 takes 4 characters for every 3 bytes.
        if data.len() > MAX_SKILL_UPLOAD.div_ceil(3) * 4 + 4 {
            return failed(format!("a skill takes at most {} KiB", MAX_SKILL_UPLOAD >> 10));
        }
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.trim()) else {
            return failed("the skill didn't arrive whole: try again");
        };
        let skill = match figcraft_format::skill::read(&bytes) {
            Ok(s) => s,
            Err(e) => return failed(e),
        };
        let same = self.orgs.iter().find(|o| o.id == org).and_then(|o| o.skills.iter().find(|k| k.name.eq_ignore_ascii_case(&skill.name)).cloned());
        let id = match &same {
            Some(k) => k.id.clone(),
            None => match token::file_id() {
                Ok(id) => id,
                Err(e) => return failed(e),
            },
        };
        let kept = Kept {
            id: id.clone(),
            name: skill.name.clone(),
            description: skill.description.clone(),
            files: skill.files.iter().map(|(p, _)| p.clone()).collect(),
            mappings: skill.mappings.is_some(),
            skipped: skill.skipped.clone(),
            by: me.email.to_lowercase(),
            uploaded: now(),
        };
        let contents = Contents {
            instructions: skill.instructions,
            files: skill.files.into_iter().map(|(path, text)| SkillFile { path, text }).collect(),
            mappings: skill.mappings.unwrap_or_default(),
        };
        if same.is_none() && self.orgs.iter().find(|o| o.id == org).is_some_and(|o| o.skills.len() >= MAX_ORG_SKILLS) {
            return failed(format!("an organization keeps at most {MAX_ORG_SKILLS} skills: remove one first"));
        }
        let path = self.skill_path(org, &id);
        let previous = std::fs::read(&path).ok();
        let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| e.to_string()).and_then(|()| write_json(&path, &contents));
        if let Err(e) = written {
            return failed(format!("couldn't keep the skill: {e}"));
        }
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            match o.skills.iter_mut().find(|k| k.id == kept.id) {
                Some(k) => *k = kept,
                None => o.skills.push(kept),
            }
            Ok(())
        });
        match done {
            Ok(()) => {
                log::info!("event=org_skill_uploaded org={org} account={}", me.id);
                self.org_skills(me, org)
            }
            Err(e) => {
                // The list didn't change: the file goes back to what it was.
                match previous {
                    Some(old) => drop(crate::disk::write_atomic(&path, &old)),
                    None => drop(std::fs::remove_file(&path)),
                }
                failed(e)
            }
        }
    }

    /// Remove `org`'s skill `key` (its id or name).
    pub(super) fn delete_skill(&mut self, me: &Account, org: &str, key: &str) -> AdminReply {
        if let Err(e) = self.may_change_skills(me, org) {
            return failed(e);
        }
        let id = match self.find_skill(org, key) {
            Ok(k) => k.id,
            Err(e) => return failed(e),
        };
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            o.skills.retain(|k| k.id != id);
            Ok(())
        });
        match done {
            Ok(()) => {
                let _ = std::fs::remove_file(self.skill_path(org, &id));
                log::info!("event=org_skill_deleted org={org} account={}", me.id);
                self.org_skills(me, org)
            }
            Err(e) => failed(e),
        }
    }

    /// Forget the skills' contents of an organization that is gone.
    pub(super) fn drop_org_skills(&self, org: &str) {
        if !org.is_empty() && !org.contains(['/', '\\', '.']) {
            let _ = std::fs::remove_dir_all(self.root.join(SKILLS_DIR).join(org));
        }
    }
}
