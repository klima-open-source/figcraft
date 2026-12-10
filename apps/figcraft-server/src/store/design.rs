//! An organization's design system: its official library (a file of one of its projects with a
//! team library published under it), the review rules its files follow (`design.configure`), where
//! it is documented and the guidelines the rules can't say.
//! Its members read it, so the app turns the library on and applies the rules in the files they
//! open from its projects; its owners and admins change it.

use figcraft_collab::message::{Account, AdminReply, MAX_ORG_DOCS_LABEL, MAX_ORG_DOCS_URL, MAX_ORG_GUIDELINES, OrgDesign, OrgDocs, OrgLibrary, Role};
use figcraft_doc::DesignReview;
use serde::{Deserialize, Serialize};

use super::Store;

/// An organization's design system as kept (in `orgs.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Design {
    /// The file its official library is published under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    #[serde(default, skip_serializing_if = "DesignReview::is_default")]
    pub review: DesignReview,
    #[serde(default, skip_serializing_if = "OrgDocs::is_empty")]
    pub docs: OrgDocs,
}

impl Design {
    pub(super) fn is_empty(&self) -> bool {
        self.library.is_none() && self.review.is_default() && self.docs.is_empty()
    }
}

/// `docs` as kept: an `https://` address without spaces, a one-line label and the guidelines, each
/// within its cap.
fn clean_docs(docs: &OrgDocs) -> Result<OrgDocs, String> {
    let url = docs.url.trim().to_string();
    if !url.is_empty() {
        let host = url.strip_prefix("https://").map(|r| r.split(['/', '?', '#']).next().unwrap_or_default()).unwrap_or_default();
        if host.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("the documentation is an https:// address".into());
        }
        if url.chars().count() > MAX_ORG_DOCS_URL {
            return Err(format!("the documentation's address is at most {MAX_ORG_DOCS_URL} characters"));
        }
    }
    let label: String = docs.label.trim().chars().filter(|c| !c.is_control()).collect();
    if label.chars().count() > MAX_ORG_DOCS_LABEL {
        return Err(format!("the documentation's label is at most {MAX_ORG_DOCS_LABEL} characters"));
    }
    let guidelines = docs.guidelines.trim().to_string();
    if guidelines.chars().count() > MAX_ORG_GUIDELINES {
        return Err(format!("the guidelines hold at most {MAX_ORG_GUIDELINES} characters"));
    }
    Ok(OrgDocs { url, label: if docs.url.trim().is_empty() { String::new() } else { label }, guidelines })
}

fn failed(reason: impl Into<String>) -> AdminReply {
    AdminReply::Failed { reason: reason.into() }
}

/// Review rules an organization may keep: within the limits a file keeps, with a grid a file reads.
fn check_review(review: &DesignReview) -> Result<(), String> {
    if let Some((what, have, max)) = review.over_limits().first() {
        return Err(format!("the review rules hold {have} {what}; a design system keeps at most {max}"));
    }
    if review.grid != 0.0 && !(review.grid.is_finite() && (figcraft_doc::GRID_MIN..=figcraft_doc::GRID_MAX).contains(&review.grid)) {
        return Err(format!("the spacing grid is {} to {} pixels", figcraft_doc::GRID_MIN, figcraft_doc::GRID_MAX));
    }
    if review.radii.iter().any(|r| !r.is_finite() || *r < 0.0) {
        return Err("a corner radius is a number of pixels, 0 or more".into());
    }
    if review.disabled.iter().any(|r| r.is_empty() || r.len() > 64 || r.chars().any(char::is_control)) {
        return Err("a turned-off rule is a rule id (design.rules lists them)".into());
    }
    Ok(())
}

impl Store {
    /// `org`'s design system as `me` (a member) sees it.
    pub(super) fn org_design(&self, me: &Account, org: &str) -> AdminReply {
        let role = match self.role_in(me, org) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        let Some(o) = self.orgs.iter().find(|o| o.id == org) else { return failed("there's no such organization here") };
        let library = o.design.library.as_ref().map(|file| {
            let entry = self.files.get(file);
            OrgLibrary {
                file: file.clone(),
                name: entry.map(|e| e.meta.name.clone()).unwrap_or_default(),
                version: entry.and_then(|e| e.meta.library.as_ref().map(|l| l.version)).unwrap_or(0),
            }
        });
        let editable = matches!(role, Role::Owner | Role::Admin);
        let mut choices: Vec<OrgLibrary> = if editable {
            self.files
                .iter()
                .filter(|(_, e)| e.meta.project.as_ref().is_some_and(|p| p.org == org))
                .filter_map(|(id, e)| e.meta.library.as_ref().map(|l| OrgLibrary { file: id.clone(), name: e.meta.name.clone(), version: l.version }))
                .collect()
        } else {
            Vec::new()
        };
        choices.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.file.cmp(&b.file)));
        AdminReply::OrgDesign(Box::new(OrgDesign {
            org: org.to_string(),
            library,
            review: o.design.review.clone(),
            editable,
            choices,
            docs: o.design.docs.clone(),
        }))
    }

    /// Set `org`'s design system (its owners and admins): `library` must be a file of one of its
    /// projects with a team library published under it.
    pub(super) fn set_org_design(&mut self, me: &Account, org: &str, docs: &OrgDocs, library: Option<&str>, review: &DesignReview) -> AdminReply {
        match self.role_in(me, org) {
            Ok(Role::Owner | Role::Admin) => {}
            Ok(_) => return failed("only the organization's owners and admins change its design system"),
            Err(e) => return failed(e),
        }
        if let Err(e) = check_review(review) {
            return failed(e);
        }
        let docs = match clean_docs(docs) {
            Ok(d) => d,
            Err(e) => return failed(e),
        };
        let library = library.map(str::trim).filter(|f| !f.is_empty()).map(str::to_string);
        if let Some(file) = &library {
            let Some(entry) = self.files.get(file) else { return failed("that library's file isn't on the server (it may have been removed)") };
            if entry.meta.project.as_ref().is_none_or(|p| p.org != org) {
                return failed("the official library must be a file of one of the organization's projects: move it into one first");
            }
            if entry.meta.library.is_none() {
                return failed(format!("\"{}\" has no team library published: publish its library to the server first", entry.meta.name));
            }
        }
        let design = Design { library, review: review.clone(), docs };
        let done = self.change_orgs(|orgs| {
            let o = orgs.iter_mut().find(|o| o.id == org).ok_or("there's no such organization here")?;
            o.design = design;
            Ok(())
        });
        match done {
            Ok(()) => {
                log::info!("event=org_design_set org={org} account={}", me.id);
                self.org_design(me, org)
            }
            Err(e) => failed(e),
        }
    }
}
