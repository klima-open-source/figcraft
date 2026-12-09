//! Home ▸ Organization: for whoever owns or administers an organization on the server for online
//! sharing (Preferences ▸ Server for online sharing), signed in there. The section is in the
//! sidebar only for them: once per account the home screen asks the server (`org.list`, quietly:
//! an unreachable server leaves the section out without an error). It shows what the
//! Organizations window does ([`crate::dialogs::orgs_embedded`]): the people and their roles,
//! inviting by email address, projects, groups and the activity.

use figcraft_engine::orgs::Role;
use serde_json::{Value, json};

use super::{Section, heading};
use crate::FigApp;
use crate::i18n::tr;
use crate::theme::Tokens;
use crate::widgets;

/// Whether the signed-in account manages an organization, as the server last said.
#[derive(Debug, Default)]
pub struct OrgCheck {
    /// The server and email address asked about (the account's sign-in), once asked.
    asked: Option<(String, String)>,
    /// True when the answer has an organization you own or administer.
    pub manages: bool,
}

/// Whether `orgs` (`org.list`'s) has one whose owner or admin you are.
pub(crate) fn manages_one(orgs: &Value) -> bool {
    orgs["orgs"].as_array().into_iter().flatten().any(|o| matches!(o["role"].as_str().and_then(Role::parse), Some(Role::Owner | Role::Admin)))
}

/// The server for online sharing and your email address there, when signed in to it.
fn account(app: &FigApp) -> Option<(String, String)> {
    let server = app.session.prefs.publish_server.trim().to_string();
    if server.is_empty() {
        return None;
    }
    let email = app.session.signed_in(&server)?.email.to_lowercase();
    Some((server, email))
}

/// Keep [`OrgCheck`] up to date with the account: ask the server again after a sign-in or a change
/// of server, forget the answer after a sign-out (and leave the section if it was shown).
pub(crate) fn check(app: &mut FigApp, ctx: &egui::Context) {
    let account = account(app);
    if app.ui.home_view.orgs.asked == account {
        return;
    }
    app.ui.home_view.orgs = OrgCheck { asked: account.clone(), manages: false };
    let Some((server, email)) = account else {
        if app.ui.home_view.section == Section::Organization {
            app.ui.home_view.section = Section::Recents;
        }
        return;
    };
    let asked = Some((server.clone(), email));
    app.run_background_quiet(
        ctx,
        "org.list",
        json!({"server": server}),
        Box::new(move |app, _, v| {
            if app.ui.home_view.orgs.asked == asked {
                app.ui.home_view.orgs.manages = manages_one(&v);
            }
        }),
    );
}

/// An `org.list` answer for the account the check is about (after creating, leaving or deleting
/// an organization): whether the section shows follows it.
pub(crate) fn seen(app: &mut FigApp, orgs: &Value) {
    let check = &mut app.ui.home_view.orgs;
    if check.asked.as_ref().is_some_and(|(server, _)| orgs["server"].as_str() == Some(server.as_str())) {
        check.manages = manages_one(orgs);
    }
}

/// The Organization section: the organizations on the server for online sharing.
pub(crate) fn section(app: &mut FigApp, ui: &mut egui::Ui, t: &Tokens) {
    heading(ui, t, tr("Organization"));
    let Some((server, _)) = account(app) else {
        widgets::label(ui, tr("Sign in to the server for online sharing in Preferences to manage your organization."), t.text_secondary);
        return;
    };
    if app.ui.orgs.as_ref().is_none_or(|o| o.server != server) {
        let ctx = ui.ctx().clone();
        crate::dialogs::orgs_start(app, &ctx, &server, false);
    }
    ui.add_space(4.0);
    crate::dialogs::orgs_embedded(app, ui);
}
