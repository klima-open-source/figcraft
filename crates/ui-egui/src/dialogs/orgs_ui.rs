//! The organizations on the server for online sharing, as Home ▸ Organization and Home ▸ Projects
//! show them ([`crate::home::org_admin`]): the state those pages keep between frames, the requests
//! that fill it, and the one window of their own, Share “file” (who a file is shared with, adding
//! people, groups and everyone signed in, and giving the file to someone else). Everything goes
//! through the `org.*`, `project.*`, `group.*`, `sharing.*` and `account.files` commands, run
//! without waiting on the server.

use egui::{Context, RichText};
use figcraft_engine::orgs::Role;
use serde_json::{Value, json};

use super::{FigApp, Tokens, regular, semibold, tr, trf, window};

/// The organizations' state while the home screen shows them.
#[derive(Debug, Default)]
pub struct OrgsUi {
    pub server: String,
    /// Whose they are: the email address signed in when they were asked for (another sign-in on
    /// the same server asks again).
    pub account: String,
    /// The organizations (`org.list`'s `orgs`), once the server answered.
    pub orgs: Option<Vec<Value>>,
    /// Who makes organizations on the server (`org.policy`), once it answered.
    pub policy: Option<Value>,
    /// The organization shown, and what `org.info` said about it.
    pub selected: Option<String>,
    pub detail: Option<Value>,
    /// A new organization's name, while one is being made in the app.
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

impl OrgsUi {
    /// Whether you may make an organization in the app: false when the server said its
    /// administrators make them; true when it said you may, or is too old to say (making one is
    /// then tried, and the server says no if it must).
    pub fn may_create(&self) -> bool {
        self.policy.as_ref().is_none_or(|p| p["create"] != false)
    }

    /// The server's admin dashboard, when it told you (you are one of its administrators).
    pub fn dashboard(&self) -> Option<String> {
        self.policy.as_ref().and_then(|p| p["dashboard"].as_str()).filter(|d| !d.is_empty()).map(str::to_string)
    }
}

/// Ask for `server`'s organizations, who makes them there, your files and those shared with you.
pub(crate) fn start(app: &mut FigApp, ctx: &Context, server: &str) {
    let account = app.session.signed_in(server).map(|a| a.email.to_lowercase()).unwrap_or_default();
    app.ui.orgs = Some(OrgsUi { server: server.to_string(), account, share_access: "edit".into(), ..OrgsUi::default() });
    reload(app, ctx, None);
    load_files(app, ctx);
    app.run_background_quiet(
        ctx,
        "org.policy",
        json!({"server": server}),
        Box::new(|app, _, v| {
            if let Some(o) = app.ui.orgs.as_mut()
                && v["server"].as_str() == Some(o.server.as_str())
            {
                o.policy = Some(v);
            }
        }),
    );
}

/// Ask for your own files and the ones shared with you.
pub(crate) fn load_files(app: &mut FigApp, ctx: &Context) {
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

/// Show who `file` is shared with, in the Share window.
pub(crate) fn load_share(app: &mut FigApp, ctx: &Context, file: &str) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    app.run_background(ctx, "sharing.info", json!({"server": server, "file": file}), Box::new(shared));
}

/// Open the Share window for `file` on `server` from anywhere (the Share button of an open file):
/// the organizations' state is made for that server first when it is for another or none.
pub(crate) fn share_file(app: &mut FigApp, ctx: &Context, server: &str, file: &str) {
    if !app.ui.orgs.as_ref().is_some_and(|o| figcraft_engine::online::same_server(&o.server, server)) {
        start(app, ctx, server);
    }
    load_share(app, ctx, file);
}

/// Who a file is shared with, as the server sent it back: show it.
fn shared(app: &mut FigApp, _: &Context, v: Value) {
    if let Some(o) = app.ui.orgs.as_mut() {
        o.share = Some(v);
    }
}

/// Run sharing command `cmd` with `params` on the server; who the file is shared with comes back
/// shown.
fn share_change(app: &mut FigApp, ctx: &Context, cmd: &str, mut params: Value) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    params["server"] = json!(o.server);
    app.run_background(ctx, cmd, params, Box::new(shared));
}

/// Ask for the list again (and for `show`'s details, when given).
pub(crate) fn reload(app: &mut FigApp, ctx: &Context, show: Option<String>) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    app.run_background(
        ctx,
        "org.list",
        json!({"server": server}),
        Box::new(move |app, ctx, v| {
            crate::home::org_admin::seen(app, &v);
            let orgs = v["orgs"].as_array().cloned().unwrap_or_default();
            let keep = app.ui.orgs.as_ref().and_then(|o| o.selected.clone()).filter(|s| orgs.iter().any(|o| o["org"].as_str() == Some(s)));
            let pick = show.or(keep).or_else(|| orgs.first().and_then(|o| o["org"].as_str()).map(str::to_string));
            if let Some(o) = app.ui.orgs.as_mut() {
                o.orgs = Some(orgs);
                if pick.is_none() {
                    o.selected = None;
                    o.detail = None;
                }
            }
            if let Some(org) = pick {
                select(app, ctx, &org);
            }
        }),
    );
}

/// Show organization `org` (asks the server who is in it).
pub(crate) fn select(app: &mut FigApp, ctx: &Context, org: &str) {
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
pub(crate) fn group_change(app: &mut FigApp, ctx: &Context, cmd: &str, mut params: Value) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    params["server"] = json!(o.server);
    app.run_background(ctx, cmd, params, Box::new(groups_shown));
}

/// Ask for what was done in `org` lately.
pub(crate) fn load_audit(app: &mut FigApp, ctx: &Context, org: &str) {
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

/// A file went into a project or moved to another: the folders and your files again.
pub(crate) fn moved(app: &mut FigApp, ctx: &Context) {
    if let Some(org) = app.ui.orgs.as_ref().and_then(|o| o.selected.clone()) {
        load_projects(app, ctx, &org);
    }
    load_files(app, ctx);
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

/// Run project command `cmd` with `params`; then the projects again (a file opened needs nothing
/// more: its tab shows it).
pub(crate) fn project_change(app: &mut FigApp, ctx: &Context, cmd: &str, mut params: Value) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    params["server"] = json!(o.server);
    // A new file opens in its tab, and its project has one file more: the folders are asked for
    // again, which asks for that project's files too.
    let opens = cmd.ends_with(".open");
    let moves = cmd == "project.moveFile";
    app.run_background(
        ctx,
        cmd,
        params,
        Box::new(move |app, ctx, v| {
            if opens {
                // Its tab is there now (open already, from its kept copy, or standing in for it
                // until it arrives): it shows at once.
                if !v.is_null() {
                    app.ui.home = false;
                }
                return;
            }
            if let Some(org) = app.ui.orgs.as_ref().and_then(|o| o.selected.clone()) {
                load_projects(app, ctx, &org);
            }
            if moves {
                load_files(app, ctx);
            }
        }),
    );
}

pub(crate) fn access_label(a: &str) -> String {
    match a {
        "edit" => tr("Can edit"),
        "comment" => tr("Can comment"),
        "view" => tr("Can view"),
        _ => tr("No access"),
    }
    .to_string()
}

/// An organization the server sent back (after any change to it): show it.
pub(crate) fn shown(app: &mut FigApp, _: &Context, v: Value) {
    if let Some(o) = app.ui.orgs.as_mut()
        && o.selected.as_deref() == v["org"].as_str()
    {
        o.detail = Some(v);
    }
}

/// Run org command `cmd` with `params` on the server; the organization comes back shown (or the
/// list again, after making, leaving, deleting or renaming one).
pub(crate) fn change(app: &mut FigApp, ctx: &Context, cmd: &str, mut params: Value) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    params["server"] = json!(o.server);
    let reload_after = matches!(cmd, "org.create" | "org.leave" | "org.delete" | "org.rename");
    let gone = matches!(cmd, "org.leave" | "org.delete");
    app.run_background(
        ctx,
        cmd,
        params,
        Box::new(move |app, ctx, v| {
            let org = if gone { None } else { v["org"].as_str().map(str::to_string) };
            if gone && let Some(o) = app.ui.orgs.as_mut() {
                o.selected = None;
                o.detail = None;
            }
            if reload_after {
                reload(app, ctx, org);
            } else {
                shown(app, ctx, v);
            }
        }),
    );
}

pub(crate) fn role_label(r: Role) -> String {
    match r {
        Role::Owner => tr("Owner"),
        Role::Admin => tr("Admin"),
        Role::Member => tr("Member"),
        Role::Guest => tr("Guest"),
    }
    .to_string()
}

/// What each role may do, in a line (the invite window says it under the choice).
pub(crate) fn role_blurb(r: Role) -> &'static str {
    match r {
        Role::Owner => tr("Everything, including deleting the organization and making other owners."),
        Role::Admin => tr("Invites people, changes roles and manages projects, groups and the design system."),
        Role::Member => tr("Works in the organization's projects as each project allows."),
        Role::Guest => tr("Sees only the files shared with them."),
    }
}

/// The commands the pages wait on: while one is on its way, their buttons wait too.
const WAITS: &[&str] = &[
    "org.list",
    "org.info",
    "org.create",
    "org.invite",
    "org.setRole",
    "org.remove",
    "org.leave",
    "org.delete",
    "org.rename",
    "project.create",
    "project.moveFile",
    "project.open",
    "project.newFile",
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
];

/// Whether a command the pages run is on its way, and your email address on its server.
pub(crate) fn context(app: &FigApp) -> (bool, String) {
    let waiting = WAITS.iter().any(|c| app.session.waiting_for(c));
    let me = app.ui.orgs.as_ref().and_then(|o| app.session.signed_in(&o.server)).map(|a| a.email.to_lowercase()).unwrap_or_default();
    (waiting, me)
}

/// What was asked in the Share window, done once it is drawn (drawing borrows the state).
#[derive(Default)]
struct ShareActs {
    run: Option<(&'static str, Value)>,
    close: bool,
    /// Copy the file's link.
    copy_link: Option<String>,
    transfer_to: Option<(String, String)>,
}

/// The Share “file” window, while a file's sharing is shown (Home ▸ Projects opens it).
pub(super) fn share_dialog(app: &mut FigApp, ctx: &Context) {
    if !app.ui.orgs.as_ref().is_some_and(|o| o.share.is_some()) {
        return;
    }
    let t = Tokens::get(ctx);
    let mut open = true;
    let mut acts = ShareActs::default();
    let (waiting, me) = context(app);
    let Some(state) = app.ui.orgs.as_mut() else { return };
    let Some(sh) = state.share.clone() else { return };
    let title = trf("Share “{name}”", &[("name", &sh["name"].as_str().unwrap_or_default())]);
    window(&title, ctx).open(&mut open).show(ctx, |ui| {
        ui.set_width(520.0);
        draw_share(ui, &t, state, &sh, waiting, &me, &mut acts);
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !crate::a11y::escape_spent(ui.ctx()) {
            acts.close = true;
        }
    });
    if !open || acts.close {
        if let Some(o) = app.ui.orgs.as_mut() {
            o.share = None;
        }
        return;
    }
    if let Some((cmd, params)) = acts.run {
        share_change(app, ctx, cmd, params);
    }
    if let Some((file, email)) = acts.transfer_to {
        transfer(app, ctx, &file, &email);
    }
    if let Some(file) = acts.copy_link
        && let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone())
    {
        crate::live::copy_file_link(app, ctx, &server, &file);
    }
}

/// Who the file has access, adding people and groups, everyone signed in, and its owner giving it
/// away.
fn draw_share(ui: &mut egui::Ui, t: &Tokens, state: &mut OrgsUi, sh: &Value, waiting: bool, me: &str, acts: &mut ShareActs) {
    let file = sh["file"].as_str().unwrap_or_default().to_string();
    let can = sh["canShare"] == true;
    crate::widgets::label(ui, &trf("Owner: {owner}", &[("owner", &sh["owner"].as_str().unwrap_or_default())]), t.text_secondary);
    ui.add_space(8.0);
    for p in sh["people"].as_array().into_iter().flatten() {
        let email = p["email"].as_str().unwrap_or_default().to_string();
        let access = p["access"].as_str().unwrap_or_default().to_string();
        let group = p["group"].as_str().map(str::to_string);
        ui.horizontal(|ui| {
            let who = match (&group, p["pending"] == true) {
                (Some(_), _) => trf("{group} (group)", &[("group", &email)]),
                (None, true) => trf("{who} (invited)", &[("who", &email)]),
                (None, false) => email.clone(),
            };
            ui.add_sized([220.0, 18.0], egui::Label::new(RichText::new(who).font(regular(12.0))).truncate());
            if !can {
                crate::widgets::label(ui, &access_label(&access), t.text_secondary);
                return;
            }
            for a in ["edit", "comment", "view"] {
                if ui.selectable_label(access == a, access_label(a)).clicked() && access != a {
                    acts.run = Some(match &group {
                        Some(g) => ("sharing.addGroup", json!({"file": file, "group": g, "access": a})),
                        None => ("sharing.add", json!({"file": file, "email": email, "access": a})),
                    });
                }
            }
            if crate::widgets::button(ui, tr("Remove"), false, !waiting).clicked() {
                acts.run = Some(match &group {
                    Some(g) => ("sharing.removeGroup", json!({"file": file, "group": g})),
                    None => ("sharing.remove", json!({"file": file, "email": email})),
                });
            }
        });
    }
    if can {
        ui.add_space(10.0);
        ui.label(RichText::new(tr("Add people")).font(semibold(12.0)));
        ui.horizontal(|ui| {
            if let Some(e) =
                crate::widgets::text_field_named(ui, egui::Id::unique("share_email"), &state.share_email, 220.0, tr("Share with (email)"))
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
                acts.run = Some(("sharing.add", json!({"file": file, "email": email, "access": state.share_access})));
                state.share_email.clear();
            }
        });
        // The shown organization's groups, to share with.
        let groups: Vec<Value> = state.groups.clone().unwrap_or_default();
        if !groups.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Share with a group:")).font(regular(12.0)));
                for g in &groups {
                    if ui.small_button(g["name"].as_str().unwrap_or_default()).clicked() && !waiting {
                        acts.run = Some(("sharing.addGroup", json!({"file": file, "group": g["group"], "access": state.share_access})));
                    }
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Anyone signed in to this server:")).font(regular(12.0)));
            let general = sh["general"].as_str().unwrap_or("none").to_string();
            for a in ["none", "view", "comment", "edit"] {
                let label = if a == "none" { tr("Restricted").to_string() } else { access_label(a) };
                if ui.selectable_label(general == a, label).clicked() && general != a {
                    acts.run = Some(("sharing.general", json!({"file": file, "access": a})));
                }
            }
        });
    }
    // Its owner gives it to someone else.
    if sh["owner"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(me)) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if let Some(e) =
                crate::widgets::text_field_named(ui, egui::Id::unique("transfer_email"), &state.transfer_email, 220.0, tr("New owner (email)"))
            {
                state.transfer_email = e;
            }
            let email = state.transfer_email.trim().to_string();
            if crate::widgets::button(ui, tr("Transfer ownership"), false, email.contains('@') && !waiting).clicked() {
                acts.transfer_to = Some((file.clone(), email));
                state.transfer_email.clear();
            }
        });
    }
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if crate::widgets::button(ui, tr("Done"), true, true).clicked() {
            acts.close = true;
        }
        if crate::widgets::button(ui, tr("Copy link"), false, !file.is_empty())
            .on_hover_text(tr("Anyone with access to this file can open it with its link."))
            .clicked()
        {
            acts.copy_link = Some(file.clone());
        }
        if waiting {
            crate::widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        }
    });
}
