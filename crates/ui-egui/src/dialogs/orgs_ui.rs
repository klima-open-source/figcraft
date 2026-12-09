//! Preferences ▸ Account ▸ Organizations…: the organizations you are in on the server for online
//! sharing, who is in each one with their role, inviting by email address and making a new one;
//! its projects, their files (opened from here) and adding your own files to one. Everything goes
//! through the `org.*`, `project.*` and `account.files` commands, run without waiting on the server.

use egui::{Context, RichText};
use figcraft_engine::orgs::Role;
use serde_json::{Value, json};

use super::{FigApp, Tokens, regular, semibold, tr, trf, window};

/// The window's state while it is open.
#[derive(Debug, Default)]
pub struct OrgsUi {
    pub server: String,
    /// The organizations (`org.list`'s `orgs`), once the server answered.
    pub orgs: Option<Vec<Value>>,
    /// The organization shown, and what `org.info` said about it.
    pub selected: Option<String>,
    pub detail: Option<Value>,
    pub new_name: String,
    pub invite_email: String,
    pub invite_role: Role,
    /// The organization's projects (`project.list`), the one shown, its files and yours.
    pub projects: Option<Vec<Value>>,
    pub project: Option<String>,
    pub project_files: Option<Vec<Value>>,
    pub my_files: Option<Vec<Value>>,
    pub new_project: String,
    /// The files others shared with you (`sharing.withMe`).
    pub shared_with_me: Option<Vec<Value>>,
    /// Who the file being shared has access (`sharing.info`), and the person being added.
    pub share: Option<Value>,
    pub share_email: String,
    pub share_access: String,
    /// The organization's groups (`group.list`), the members being edited by group id, a new
    /// group's name, and its activity (`org.audit`) once asked for.
    pub groups: Option<Vec<Value>>,
    pub group_edit: std::collections::BTreeMap<String, String>,
    pub new_group: String,
    pub audit: Option<Vec<Value>>,
    /// Who the file being shared is given to (`sharing.transfer`).
    pub transfer_email: String,
}

/// Open the window for `server` and ask for its organizations.
pub(crate) fn open_orgs(app: &mut FigApp, ctx: &Context, server: &str) {
    app.ui.orgs = Some(OrgsUi { server: server.to_string(), share_access: "edit".into(), ..OrgsUi::default() });
    reload(app, ctx, None);
    load_files(app, ctx);
}

/// Ask for your own files and the ones shared with you.
fn load_files(app: &mut FigApp, ctx: &Context) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    app.run_background(
        ctx,
        "sharing.withMe",
        json!({"server": server}),
        Box::new(|app, _, v| {
            if let Some(o) = app.ui.orgs.as_mut() {
                o.shared_with_me = Some(v["files"].as_array().cloned().unwrap_or_default());
            }
        }),
    );
    app.run_background(
        ctx,
        "account.files",
        json!({"server": server}),
        Box::new(|app, _, v| {
            if let Some(o) = app.ui.orgs.as_mut() {
                o.my_files = Some(v["files"].as_array().cloned().unwrap_or_default());
            }
        }),
    );
}

/// Show who `file` is shared with.
fn load_share(app: &mut FigApp, ctx: &Context, file: &str) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    app.run_background(ctx, "sharing.info", json!({"server": server, "file": file}), Box::new(shared));
}

/// Who a file is shared with, as the server sent it back: show it.
fn shared(app: &mut FigApp, _: &Context, v: Value) {
    if let Some(o) = app.ui.orgs.as_mut() {
        o.share = Some(v);
    }
}

/// Run sharing command `cmd` with `params` on the window's server; who the file is shared with
/// comes back shown.
fn share_change(app: &mut FigApp, ctx: &Context, cmd: &str, mut params: Value) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    params["server"] = json!(o.server);
    app.run_background(ctx, cmd, params, Box::new(shared));
}

/// Ask for the list again (and for `show`'s details, when given).
fn reload(app: &mut FigApp, ctx: &Context, show: Option<String>) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    app.run_background(
        ctx,
        "org.list",
        json!({"server": server}),
        Box::new(move |app, ctx, v| {
            let orgs = v["orgs"].as_array().cloned().unwrap_or_default();
            let pick = show.or_else(|| orgs.first().and_then(|o| o["org"].as_str()).map(str::to_string));
            if let Some(o) = app.ui.orgs.as_mut() {
                o.orgs = Some(orgs);
            }
            if let Some(org) = pick {
                select(app, ctx, &org);
            }
        }),
    );
}

/// Show organization `org` (asks the server who is in it).
fn select(app: &mut FigApp, ctx: &Context, org: &str) {
    let Some(state) = app.ui.orgs.as_mut() else { return };
    state.selected = Some(org.to_string());
    state.detail = None;
    state.projects = None;
    state.project = None;
    state.project_files = None;
    let server = state.server.clone();
    app.run_background(ctx, "org.info", json!({"server": server, "org": org}), Box::new(shown));
    load_projects(app, ctx, org);
    load_groups(app, ctx, org);
}

/// Ask for `org`'s groups.
fn load_groups(app: &mut FigApp, ctx: &Context, org: &str) {
    let Some(state) = app.ui.orgs.as_mut() else { return };
    state.groups = None;
    state.group_edit.clear();
    state.audit = None;
    let server = state.server.clone();
    app.run_background(ctx, "group.list", json!({"server": server, "org": org}), Box::new(groups_shown));
}

fn groups_shown(app: &mut FigApp, _: &Context, v: Value) {
    if let Some(o) = app.ui.orgs.as_mut() {
        o.groups = Some(v["groups"].as_array().cloned().unwrap_or_default());
        o.group_edit.clear();
    }
}

/// Run group command `cmd` with `params`; the groups come back shown.
fn group_change(app: &mut FigApp, ctx: &Context, cmd: &str, mut params: Value) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    params["server"] = json!(o.server);
    app.run_background(ctx, cmd, params, Box::new(groups_shown));
}

/// Ask for what was done in `org` lately.
fn load_audit(app: &mut FigApp, ctx: &Context, org: &str) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    app.run_background(
        ctx,
        "org.audit",
        json!({"server": server, "org": org}),
        Box::new(|app, _, v| {
            if let Some(o) = app.ui.orgs.as_mut() {
                o.audit = Some(v["entries"].as_array().cloned().unwrap_or_default());
            }
        }),
    );
}

/// Give the file being shared to someone else: it leaves your files.
fn transfer(app: &mut FigApp, ctx: &Context, file: &str, email: &str) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    app.run_background(
        ctx,
        "sharing.transfer",
        json!({"server": server, "file": file, "email": email}),
        Box::new(|app, ctx, v| {
            let who = v["owner"].as_str().unwrap_or_default().to_string();
            app.toast(trf("Now {who} owns it", &[("who", &who)]));
            if let Some(o) = app.ui.orgs.as_mut() {
                o.share = None;
            }
            load_files(app, ctx);
        }),
    );
}

/// Ask for `org`'s projects.
fn load_projects(app: &mut FigApp, ctx: &Context, org: &str) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    let org_id = org.to_string();
    app.run_background(
        ctx,
        "project.list",
        json!({"server": server, "org": org}),
        Box::new(move |app, _, v| {
            if let Some(o) = app.ui.orgs.as_mut()
                && o.selected.as_deref() == Some(org_id.as_str())
            {
                o.projects = Some(v["projects"].as_array().cloned().unwrap_or_default());
            }
        }),
    );
}

/// Show project `project` of the selected organization: its files, and yours to add.
fn open_project(app: &mut FigApp, ctx: &Context, project: &str) {
    let Some(state) = app.ui.orgs.as_mut() else { return };
    let (Some(org), server) = (state.selected.clone(), state.server.clone()) else { return };
    state.project = Some(project.to_string());
    state.project_files = None;
    let pid = project.to_string();
    app.run_background(
        ctx,
        "project.files",
        json!({"server": server, "org": org, "project": project}),
        Box::new(move |app, _, v| {
            if let Some(o) = app.ui.orgs.as_mut()
                && o.project.as_deref() == Some(pid.as_str())
            {
                o.project_files = Some(v["files"].as_array().cloned().unwrap_or_default());
            }
        }),
    );
    app.run_background(
        ctx,
        "account.files",
        json!({"server": server}),
        Box::new(|app, _, v| {
            if let Some(o) = app.ui.orgs.as_mut() {
                o.my_files = Some(v["files"].as_array().cloned().unwrap_or_default());
            }
        }),
    );
}

/// Run project command `cmd` with `params`; then the projects (and the one shown) again.
fn project_change(app: &mut FigApp, ctx: &Context, cmd: &str, mut params: Value) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    params["server"] = json!(o.server);
    let opens = cmd.ends_with(".open");
    app.run_background(
        ctx,
        cmd,
        params,
        Box::new(move |app, ctx, _| {
            if opens {
                app.ui.orgs = None;
                return;
            }
            let Some((org, project)) = app.ui.orgs.as_ref().map(|o| (o.selected.clone(), o.project.clone())) else { return };
            if let Some(org) = org {
                load_projects(app, ctx, &org);
            }
            if let Some(p) = project {
                open_project(app, ctx, &p);
            }
        }),
    );
}

fn access_label(a: &str) -> String {
    match a {
        "edit" => tr("Can edit"),
        "comment" => tr("Can comment"),
        "view" => tr("Can view"),
        _ => tr("No access"),
    }
    .to_string()
}

/// An organization the server sent back (after any change to it): show it.
fn shown(app: &mut FigApp, _: &Context, v: Value) {
    if let Some(o) = app.ui.orgs.as_mut()
        && o.selected.as_deref() == v["org"].as_str()
    {
        o.detail = Some(v);
    }
}

/// Run org command `cmd` with `params` on the window's server; the organization comes back shown.
fn change(app: &mut FigApp, ctx: &Context, cmd: &str, mut params: Value) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    params["server"] = json!(o.server);
    let reload_after = matches!(cmd, "org.create" | "org.leave" | "org.delete" | "org.rename");
    app.run_background(
        ctx,
        cmd,
        params,
        Box::new(move |app, ctx, v| {
            let org = v["org"].as_str().map(str::to_string);
            if reload_after {
                reload(app, ctx, org);
            } else {
                shown(app, ctx, v);
            }
        }),
    );
}

fn role_label(r: Role) -> String {
    match r {
        Role::Owner => tr("Owner"),
        Role::Admin => tr("Admin"),
        Role::Member => tr("Member"),
        Role::Guest => tr("Guest"),
    }
    .to_string()
}

pub(super) fn orgs_dialog(app: &mut FigApp, ctx: &Context) {
    if app.ui.orgs.is_none() {
        return;
    }
    let t = Tokens::get(ctx);
    let mut open = true;
    // What was asked this frame, done once the window is drawn (the closures borrow the state).
    let mut select_org: Option<String> = None;
    let mut run: Option<(&'static str, Value)> = None;
    let mut project_run: Option<(&'static str, Value)> = None;
    let mut show_project: Option<String> = None;
    let mut share_file: Option<String> = None;
    let mut share_run: Option<(&'static str, Value)> = None;
    let mut close_share = false;
    let mut group_run: Option<(&'static str, Value)> = None;
    let mut audit_org: Option<String> = None;
    let mut transfer_to: Option<(String, String)> = None;
    let waiting = [
        "org.list",
        "org.info",
        "org.create",
        "org.invite",
        "org.setRole",
        "org.remove",
        "org.leave",
        "org.delete",
        "project.create",
        "project.moveFile",
        "project.open",
        "sharing.add",
        "sharing.remove",
        "sharing.general",
        "sharing.open",
        "sharing.transfer",
        "sharing.addGroup",
        "sharing.removeGroup",
        "group.create",
        "group.setMembers",
        "group.delete",
    ]
    .iter()
    .any(|c| app.session.waiting_for(c));
    let me = app.ui.orgs.as_ref().and_then(|o| app.session.signed_in(&o.server)).map(|a| a.email.to_lowercase()).unwrap_or_default();
    let Some(state) = app.ui.orgs.as_mut() else { return };
    window(tr("Organizations"), ctx).open(&mut open).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.label(RichText::new(trf("On {server}", &[("server", &state.server)])).color(t.text_secondary).font(regular(11.0)));
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            // The organizations you are in, then a new one.
            ui.vertical(|ui| {
                ui.set_width(180.0);
                match &state.orgs {
                    None => crate::widgets::label(ui, tr("Asking the server…"), t.text_secondary),
                    Some(list) if list.is_empty() => crate::widgets::label(ui, tr("You aren't in an organization yet."), t.text_secondary),
                    Some(list) => {
                        for o in list {
                            let id = o["org"].as_str().unwrap_or_default();
                            let on = state.selected.as_deref() == Some(id);
                            let label = o["name"].as_str().unwrap_or_default();
                            if ui.selectable_label(on, label).clicked() && !on {
                                select_org = Some(id.to_string());
                            }
                        }
                    }
                }
                ui.add_space(12.0);
                ui.label(RichText::new(tr("New organization")).font(semibold(11.0)));
                if let Some(name) =
                    crate::widgets::text_field_named(ui, egui::Id::unique("org_new_name"), &state.new_name, 170.0, tr("New organization"))
                {
                    state.new_name = name;
                }
                let name = state.new_name.trim().to_string();
                if crate::widgets::button(ui, tr("Create"), false, !name.is_empty() && !waiting).clicked() {
                    run = Some(("org.create", json!({"name": name})));
                    state.new_name.clear();
                }
                // Files others shared with you, and your own (to share).
                ui.add_space(12.0);
                ui.label(RichText::new(tr("Shared with you")).font(semibold(11.0)));
                match &state.shared_with_me {
                    None => crate::widgets::label(ui, tr("Asking the server…"), t.text_secondary),
                    Some(files) if files.is_empty() => crate::widgets::label(ui, tr("Nothing yet."), t.text_secondary),
                    Some(files) => {
                        for f in files {
                            let file = f["file"].as_str().unwrap_or_default().to_string();
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [110.0, 18.0],
                                    egui::Label::new(RichText::new(f["name"].as_str().unwrap_or_default()).font(regular(11.0))).truncate(),
                                );
                                if crate::widgets::button(ui, tr("Open"), false, !waiting).clicked() {
                                    project_run = Some(("sharing.open", json!({"file": file})));
                                }
                            });
                        }
                    }
                }
                ui.add_space(12.0);
                ui.label(RichText::new(tr("Your files")).font(semibold(11.0)));
                for f in state.my_files.iter().flatten() {
                    let file = f["file"].as_str().unwrap_or_default().to_string();
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [110.0, 18.0],
                            egui::Label::new(RichText::new(f["name"].as_str().unwrap_or_default()).font(regular(11.0))).truncate(),
                        );
                        if crate::widgets::button(ui, tr("Share…"), false, true).clicked() {
                            share_file = Some(file);
                        }
                    });
                }
            });
            ui.separator();
            // Who is in the one shown.
            ui.vertical(|ui| {
                let Some(d) = state.detail.clone() else {
                    if state.selected.is_some() {
                        crate::widgets::label(ui, tr("Asking the server…"), t.text_secondary);
                    }
                    return;
                };
                let org = d["org"].as_str().unwrap_or_default().to_string();
                let mine = d["role"].as_str().and_then(Role::parse).unwrap_or(Role::Guest);
                let manages = matches!(mine, Role::Owner | Role::Admin);
                ui.label(RichText::new(d["name"].as_str().unwrap_or_default()).font(semibold(13.0)));
                crate::widgets::label(ui, &trf("Your role: {role}", &[("role", &role_label(mine))]), t.text_secondary);
                ui.add_space(8.0);
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for p in d["people"].as_array().into_iter().flatten() {
                        let email = p["email"].as_str().unwrap_or_default().to_string();
                        let role = p["role"].as_str().and_then(Role::parse).unwrap_or(Role::Guest);
                        let name = p["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&email).to_string();
                        ui.horizontal(|ui| {
                            let who = if p["pending"] == true { trf("{who} (invited)", &[("who", &name)]) } else { name.clone() };
                            ui.add_sized([190.0, 18.0], egui::Label::new(RichText::new(who).font(regular(11.0))).truncate()).on_hover_text(&email);
                            // An owner manages everyone; an admin everyone but owners, and makes no owners.
                            let can = manages && (mine == Role::Owner || role != Role::Owner) && email != me;
                            if can {
                                for r in Role::ALL {
                                    if r == Role::Owner && mine != Role::Owner {
                                        continue;
                                    }
                                    if ui.selectable_label(r == role, role_label(r)).clicked() && r != role {
                                        run = Some(("org.setRole", json!({"org": org, "email": email, "role": r.id()})));
                                    }
                                }
                                if crate::widgets::button(ui, tr("Remove"), false, !waiting).clicked() {
                                    run = Some(("org.remove", json!({"org": org, "email": email})));
                                }
                            } else {
                                crate::widgets::label(ui, &role_label(role), t.text_secondary);
                            }
                        });
                    }
                });
                if manages {
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("Invite by email")).font(semibold(11.0)));
                    ui.horizontal(|ui| {
                        if let Some(e) = crate::widgets::text_field_named(
                            ui,
                            egui::Id::unique("org_invite_email"),
                            &state.invite_email,
                            200.0,
                            tr("Invite by email"),
                        ) {
                            state.invite_email = e;
                        }
                        for r in Role::ALL {
                            if r == Role::Owner && mine != Role::Owner {
                                continue;
                            }
                            if ui.selectable_label(state.invite_role == r, role_label(r)).clicked() {
                                state.invite_role = r;
                            }
                        }
                    });
                    let email = state.invite_email.trim().to_string();
                    if crate::widgets::button(ui, tr("Invite"), true, email.contains('@') && !waiting).clicked() {
                        run = Some(("org.invite", json!({"org": org, "email": email, "role": state.invite_role.id()})));
                        state.invite_email.clear();
                    }
                    crate::widgets::label(ui, tr("They are in the organization the first time they sign in with that address."), t.text_secondary);
                }
                // Its projects (none shown to guests).
                ui.add_space(12.0);
                ui.label(RichText::new(tr("Projects")).font(semibold(11.0)));
                match &state.projects {
                    None => crate::widgets::label(ui, tr("Asking the server…"), t.text_secondary),
                    Some(list) if list.is_empty() => crate::widgets::label(ui, tr("No projects yet."), t.text_secondary),
                    Some(list) => {
                        for p in list {
                            let id = p["project"].as_str().unwrap_or_default();
                            let on = state.project.as_deref() == Some(id);
                            let label =
                                format!("{} · {}", p["name"].as_str().unwrap_or_default(), access_label(p["yours"].as_str().unwrap_or_default()));
                            if ui.selectable_label(on, label).clicked() && !on {
                                show_project = Some(id.to_string());
                            }
                        }
                    }
                }
                if let Some(pid) = state.project.clone() {
                    ui.add_space(6.0);
                    match &state.project_files {
                        None => crate::widgets::label(ui, tr("Asking the server…"), t.text_secondary),
                        Some(files) if files.is_empty() => crate::widgets::label(ui, tr("This project has no files yet."), t.text_secondary),
                        Some(files) => {
                            for f in files {
                                let file = f["file"].as_str().unwrap_or_default().to_string();
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [260.0, 18.0],
                                        egui::Label::new(RichText::new(f["name"].as_str().unwrap_or_default()).font(regular(11.0))).truncate(),
                                    );
                                    if crate::widgets::button(ui, tr("Open"), false, !waiting).clicked() {
                                        project_run = Some(("project.open", json!({"file": file.clone()})));
                                    }
                                    if crate::widgets::button(ui, tr("Share…"), false, true).clicked() {
                                        share_file = Some(file);
                                    }
                                });
                            }
                        }
                    }
                    // Your files not in this project yet, to add.
                    let inside: Vec<String> = state.project_files.iter().flatten().filter_map(|f| f["file"].as_str().map(str::to_string)).collect();
                    let yours: Vec<&Value> =
                        state.my_files.iter().flatten().filter(|f| f["file"].as_str().is_some_and(|id| !inside.iter().any(|i| i == id))).collect();
                    if mine != Role::Guest && !yours.is_empty() {
                        ui.add_space(4.0);
                        crate::widgets::label(ui, tr("Add one of your files:"), t.text_secondary);
                        for f in yours {
                            let file = f["file"].as_str().unwrap_or_default().to_string();
                            if ui.small_button(f["name"].as_str().unwrap_or_default()).clicked() && !waiting {
                                project_run = Some(("project.moveFile", json!({"file": file, "org": org, "project": pid})));
                            }
                        }
                    }
                }
                if mine != Role::Guest {
                    ui.horizontal(|ui| {
                        if let Some(n) =
                            crate::widgets::text_field_named(ui, egui::Id::unique("org_new_project"), &state.new_project, 200.0, tr("New project"))
                        {
                            state.new_project = n;
                        }
                        let name = state.new_project.trim().to_string();
                        if crate::widgets::button(ui, tr("New project"), false, !name.is_empty() && !waiting).clicked() {
                            project_run = Some(("project.create", json!({"org": org, "name": name})));
                            state.new_project.clear();
                        }
                    });
                }
                // Its groups: who is in each (owners and admins change that).
                ui.add_space(12.0);
                ui.label(RichText::new(tr("Groups")).font(semibold(11.0)));
                match &state.groups {
                    None => crate::widgets::label(ui, tr("Asking the server…"), t.text_secondary),
                    Some(list) if list.is_empty() => crate::widgets::label(ui, tr("No groups yet."), t.text_secondary),
                    Some(list) => {
                        for g in list.clone() {
                            let id = g["id"].as_str().unwrap_or_default().to_string();
                            let members: Vec<&str> = g["members"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                            let joined = members.join(", ");
                            ui.label(RichText::new(g["name"].as_str().unwrap_or_default()).font(regular(11.0)));
                            if manages {
                                ui.horizontal(|ui| {
                                    let shown = state.group_edit.get(&id).cloned().unwrap_or_else(|| joined.clone());
                                    let name = trf("Members of {group}", &[("group", &g["name"].as_str().unwrap_or_default())]);
                                    if let Some(v) =
                                        crate::widgets::text_field_named(ui, egui::Id::unique(("group_members", id.as_str())), &shown, 260.0, &name)
                                    {
                                        state.group_edit.insert(id.clone(), v);
                                    }
                                    if crate::widgets::button(ui, tr("Save"), false, state.group_edit.contains_key(&id) && !waiting).clicked() {
                                        let emails: Vec<String> =
                                            shown.split([',', ' ', ';']).map(str::trim).filter(|e| !e.is_empty()).map(str::to_string).collect();
                                        group_run = Some(("group.setMembers", json!({"org": org, "group": id, "emails": emails})));
                                    }
                                    if crate::widgets::button(ui, tr("Delete"), false, !waiting).clicked() {
                                        group_run = Some(("group.delete", json!({"org": org, "group": id})));
                                    }
                                });
                            } else {
                                crate::widgets::label(ui, &joined, t.text_secondary);
                            }
                        }
                    }
                }
                if manages {
                    ui.horizontal(|ui| {
                        if let Some(n) =
                            crate::widgets::text_field_named(ui, egui::Id::unique("org_new_group"), &state.new_group, 200.0, tr("New group"))
                        {
                            state.new_group = n;
                        }
                        let name = state.new_group.trim().to_string();
                        if crate::widgets::button(ui, tr("New group"), false, !name.is_empty() && !waiting).clicked() {
                            group_run = Some(("group.create", json!({"org": org, "name": name})));
                            state.new_group.clear();
                        }
                    });
                    // What was done in it lately.
                    ui.add_space(8.0);
                    if crate::widgets::button(ui, tr("Activity"), false, true).clicked() {
                        audit_org = Some(org.clone());
                    }
                    if let Some(entries) = &state.audit {
                        egui::ScrollArea::vertical().id_salt("org_audit").max_height(140.0).show(ui, |ui| {
                            if entries.is_empty() {
                                crate::widgets::label(ui, tr("Nothing yet."), t.text_secondary);
                            }
                            for e in entries {
                                let when = figcraft_engine::live::utc_date(e["at"].as_u64().unwrap_or_default());
                                let line = format!(
                                    "{when} · {} · {} {}",
                                    e["by"].as_str().unwrap_or_default(),
                                    e["action"].as_str().unwrap_or_default(),
                                    e["detail"].as_str().unwrap_or_default()
                                );
                                crate::widgets::label(ui, &line, t.text_secondary);
                            }
                        });
                    }
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if crate::widgets::button(ui, tr("Leave"), false, !waiting).clicked() {
                        run = Some(("org.leave", json!({"org": org})));
                    }
                    if mine == Role::Owner && crate::widgets::button(ui, tr("Delete organization"), false, !waiting).clicked() {
                        run = Some(("org.delete", json!({"org": org})));
                    }
                });
            });
        });
        // Who the file being shared has access.
        if let Some(sh) = state.share.clone() {
            ui.separator();
            let file = sh["file"].as_str().unwrap_or_default().to_string();
            let can = sh["canShare"] == true;
            ui.horizontal(|ui| {
                ui.label(RichText::new(trf("Share “{name}”", &[("name", &sh["name"].as_str().unwrap_or_default())])).font(semibold(13.0)));
                if crate::widgets::button(ui, tr("Done"), false, true).clicked() {
                    close_share = true;
                }
            });
            crate::widgets::label(ui, &trf("Owner: {owner}", &[("owner", &sh["owner"].as_str().unwrap_or_default())]), t.text_secondary);
            for p in sh["people"].as_array().into_iter().flatten() {
                let email = p["email"].as_str().unwrap_or_default().to_string();
                let access = p["access"].as_str().unwrap_or_default().to_string();
                // A group: changed and removed by its id.
                if let Some(group) = p["group"].as_str().map(str::to_string) {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [220.0, 18.0],
                            egui::Label::new(RichText::new(trf("{group} (group)", &[("group", &email)])).font(regular(11.0))).truncate(),
                        );
                        if can {
                            for a in ["edit", "comment", "view"] {
                                if ui.selectable_label(access == a, access_label(a)).clicked() && access != a {
                                    share_run = Some(("sharing.addGroup", json!({"file": file, "group": group, "access": a})));
                                }
                            }
                            if crate::widgets::button(ui, tr("Remove"), false, !waiting).clicked() {
                                share_run = Some(("sharing.removeGroup", json!({"file": file, "group": group})));
                            }
                        } else {
                            crate::widgets::label(ui, &access_label(&access), t.text_secondary);
                        }
                    });
                    continue;
                }
                ui.horizontal(|ui| {
                    let who = if p["pending"] == true { trf("{who} (invited)", &[("who", &email)]) } else { email.clone() };
                    ui.add_sized([220.0, 18.0], egui::Label::new(RichText::new(who).font(regular(11.0))).truncate());
                    if can {
                        for a in ["edit", "comment", "view"] {
                            if ui.selectable_label(access == a, access_label(a)).clicked() && access != a {
                                share_run = Some(("sharing.add", json!({"file": file, "email": email, "access": a})));
                            }
                        }
                        if crate::widgets::button(ui, tr("Remove"), false, !waiting).clicked() {
                            share_run = Some(("sharing.remove", json!({"file": file, "email": email})));
                        }
                    } else {
                        crate::widgets::label(ui, &access_label(&access), t.text_secondary);
                    }
                });
            }
            if can {
                ui.horizontal(|ui| {
                    if let Some(e) =
                        crate::widgets::text_field_named(ui, egui::Id::unique("share_email"), &state.share_email, 200.0, tr("Share with (email)"))
                    {
                        state.share_email = e;
                    }
                    for a in ["edit", "comment", "view"] {
                        if ui.selectable_label(state.share_access == a, access_label(a)).clicked() {
                            state.share_access = a.to_string();
                        }
                    }
                    let email = state.share_email.trim().to_string();
                    if crate::widgets::button(ui, tr("Share"), true, email.contains('@') && !waiting).clicked() {
                        share_run = Some(("sharing.add", json!({"file": file, "email": email, "access": state.share_access})));
                        state.share_email.clear();
                    }
                });
                // The selected organization's groups, to share with.
                let groups: Vec<Value> = state.groups.clone().unwrap_or_default();
                if !groups.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(tr("Share with a group:")).font(regular(11.0)));
                        for g in &groups {
                            if ui.small_button(g["name"].as_str().unwrap_or_default()).clicked() && !waiting {
                                share_run = Some(("sharing.addGroup", json!({"file": file, "group": g["group"], "access": state.share_access})));
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Anyone signed in to this server:")).font(regular(11.0)));
                    let general = sh["general"].as_str().unwrap_or("none").to_string();
                    for a in ["none", "view", "comment", "edit"] {
                        let label = if a == "none" { tr("Restricted").to_string() } else { access_label(a) };
                        if ui.selectable_label(general == a, label).clicked() && general != a {
                            share_run = Some(("sharing.general", json!({"file": file, "access": a})));
                        }
                    }
                });
            }
            // Its owner gives it to someone else.
            if sh["owner"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(&me)) {
                ui.horizontal(|ui| {
                    if let Some(e) = crate::widgets::text_field_named(
                        ui,
                        egui::Id::unique("transfer_email"),
                        &state.transfer_email,
                        200.0,
                        tr("New owner (email)"),
                    ) {
                        state.transfer_email = e;
                    }
                    let email = state.transfer_email.trim().to_string();
                    if crate::widgets::button(ui, tr("Transfer ownership"), false, email.contains('@') && !waiting).clicked() {
                        transfer_to = Some((file.clone(), email));
                        state.transfer_email.clear();
                    }
                });
            }
        }
        if waiting {
            ui.add_space(6.0);
            crate::widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        }
    });
    if !open {
        app.ui.orgs = None;
        return;
    }
    if let Some(org) = select_org {
        select(app, ctx, &org);
    }
    if let Some((cmd, params)) = run {
        change(app, ctx, cmd, params);
    }
    if let Some(p) = show_project {
        open_project(app, ctx, &p);
    }
    if let Some((cmd, params)) = project_run {
        project_change(app, ctx, cmd, params);
    }
    if let Some(file) = share_file {
        load_share(app, ctx, &file);
    }
    if let Some((cmd, params)) = share_run {
        share_change(app, ctx, cmd, params);
    }
    if close_share && let Some(o) = app.ui.orgs.as_mut() {
        o.share = None;
    }
    if let Some((cmd, params)) = group_run {
        group_change(app, ctx, cmd, params);
    }
    if let Some(org) = audit_org {
        load_audit(app, ctx, &org);
    }
    if let Some((file, email)) = transfer_to {
        transfer(app, ctx, &file, &email);
    }
}
