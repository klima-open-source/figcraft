//! Home ▸ Organization: for whoever owns or administers an organization on the server for online
//! sharing (Preferences ▸ Server for online sharing), signed in there. The section is in the
//! sidebar only for them: once per account the home screen asks the server (`org.list`, quietly:
//! an unreachable server leaves the section out without an error).
//!
//! The page is an administration console laid out as such consoles usually are: a header with the
//! organization and the one primary action (Invite people), then tabs. People is a table (person,
//! role, when added, a row menu) with a search and a role filter; Groups, Projects and Activity
//! follow, and Settings keeps renaming, leaving and deleting apart. It runs the same `org.*`,
//! `project.*` and `group.*` commands as the Organizations window ([`crate::dialogs::orgs_ui`]),
//! on the same state, so the two stay in step. Text is in egui labels, so it is in the
//! accessibility tree; tabs are tab nodes and every control is named.

use egui::{Align, CornerRadius, Id, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use figcraft_engine::orgs::Role;
use serde_json::{Value, json};

use super::{Section, focus_ring};
use crate::FigApp;
use crate::a11y;
use crate::dialogs::orgs_ui::{self, access_label, role_label};
use crate::i18n::{tr, tr_noop, trf};
use crate::icons::{self, Icon};
use crate::theme::{Tokens, regular, semibold};
use crate::widgets;

/// Whether the signed-in account manages an organization, as the server last said.
#[derive(Debug, Default)]
pub struct OrgCheck {
    /// The server and email address asked about (the account's sign-in), once asked.
    asked: Option<(String, String)>,
    /// True when the answer has an organization you own or administer.
    pub manages: bool,
    /// True when it has one whose projects you see (any role but guest): Projects shows.
    pub member: bool,
}

impl OrgCheck {
    /// The check already answered for `email` on `server` (tests: no server to ask).
    #[cfg(test)]
    pub(crate) fn answered(server: &str, email: &str, manages: bool) -> Self {
        OrgCheck { asked: Some((server.to_string(), email.to_string())), manages, member: true }
    }
}

/// Whether `orgs` (`org.list`'s) has one whose owner or admin you are.
pub(crate) fn manages_one(orgs: &Value) -> bool {
    orgs["orgs"].as_array().into_iter().flatten().any(|o| matches!(o["role"].as_str().and_then(Role::parse), Some(Role::Owner | Role::Admin)))
}

/// Whether `orgs` has one whose projects you see: any role but guest.
pub(crate) fn member_of_one(orgs: &Value) -> bool {
    orgs["orgs"].as_array().into_iter().flatten().any(|o| o["role"].as_str().and_then(Role::parse).is_some_and(|r| r != Role::Guest))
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
    app.ui.home_view.orgs = OrgCheck { asked: account.clone(), manages: false, member: false };
    let Some((server, email)) = account else {
        if matches!(app.ui.home_view.section, Section::Organization | Section::Projects) {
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
                app.ui.home_view.orgs.member = member_of_one(&v);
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
        check.member = member_of_one(orgs);
    }
}

/// The page's tabs, left to right.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OrgTab {
    #[default]
    People,
    Groups,
    DesignSystem,
    Skills,
    Activity,
    Settings,
}

impl OrgTab {
    const ALL: [(OrgTab, &'static str); 6] = [
        (OrgTab::People, tr_noop("People")),
        (OrgTab::Groups, tr_noop("Groups")),
        (OrgTab::DesignSystem, tr_noop("Design system")),
        (OrgTab::Skills, tr_noop("Skills")),
        (OrgTab::Activity, tr_noop("Activity")),
        (OrgTab::Settings, tr_noop("Settings")),
    ];
}

/// What the page keeps between frames (the organization's data is in [`orgs_ui::OrgsUi`]).
#[derive(Debug, Default)]
pub struct OrgPage {
    pub tab: OrgTab,
    /// The People search and role filter.
    pub query: String,
    pub role: Option<Role>,
    /// The invite form is open (and its field takes focus once).
    pub inviting: bool,
    focus_invite: bool,
    /// The organization whose activity was asked for.
    audit_for: Option<String>,
    /// A new name being typed in Settings, and a delete waiting for its confirmation.
    pub rename: Option<String>,
    pub confirm_delete: bool,
    /// Projects: the folder open (a project id), how folders are ordered and shown, and each
    /// folder's files as the server last listed them (for its tiles and last change), with the
    /// organization they were asked for.
    pub folder: Option<String>,
    pub sort: FolderSort,
    pub as_list: bool,
    pub(crate) previews: std::collections::BTreeMap<String, Vec<Value>>,
    /// Each folder's file count when its files were asked for: a new count asks again.
    pub(crate) previewed: std::collections::BTreeMap<String, u64>,
    /// A folder's files are on their way (one request at a time: a second would replace it).
    loading: bool,
    previews_org: String,
    /// The name typed for a new file in the open folder.
    pub new_file: String,
    /// Design system: the organization asked about, its answer (`org.designSystem`) and the form.
    design_for: Option<String>,
    pub(crate) design: Option<Value>,
    pub(crate) design_form: DesignForm,
    /// The project a Kligma file uploaded as the design system goes into.
    pub(crate) design_project: Option<String>,
    /// Skills: the organization asked about, its answer (`org.skills`) and the skill being read
    /// (`org.skill`).
    skills_for: Option<String>,
    pub(crate) skills: Option<Value>,
    pub(crate) skill_view: Option<Value>,
}

impl OrgPage {
    /// The Design system tab as the server answered `design` for `org` (tests: no server to ask).
    #[cfg(test)]
    pub(crate) fn prime_design(&mut self, org: &str, design: Value) {
        self.design_for = Some(org.to_string());
        self.design_form = DesignForm::from(&design);
        self.design = Some(design);
    }

    /// The Skills tab as the server answered `list` for `org` (tests).
    #[cfg(test)]
    pub(crate) fn prime_skills(&mut self, org: &str, list: Value) {
        self.skills_for = Some(org.to_string());
        self.skills = Some(list);
    }
}

/// The Design system tab's form, filled from the server's answer.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DesignForm {
    /// The official library's file, or none.
    pub library: Option<String>,
    pub preset: String,
    pub grid: String,
    /// Comma-separated radii in pixels, and brand colours as `#RRGGBB`.
    pub radii: String,
    pub brand: String,
    /// Where its documentation is, its label, and the written guidelines.
    pub docs_url: String,
    pub docs_label: String,
    pub guidelines: String,
}

impl DesignForm {
    /// The form for `design` (an `org.designSystem` answer).
    pub(crate) fn from(design: &Value) -> Self {
        let review = &design["review"];
        let join = |v: &Value| {
            v.as_array()
                .into_iter()
                .flatten()
                .map(|x| x.as_f64().map_or_else(|| x.as_str().unwrap_or_default().to_string(), |n| n.to_string()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        DesignForm {
            library: design["library"]["file"].as_str().map(str::to_string),
            preset: review["preset"].as_str().unwrap_or("recommended").to_string(),
            grid: review["grid"].as_f64().map(|g| g.to_string()).unwrap_or_default(),
            radii: join(&review["radii"]),
            brand: join(&review["brand"]),
            docs_url: design["docs"]["url"].as_str().unwrap_or_default().to_string(),
            docs_label: design["docs"]["label"].as_str().unwrap_or_default().to_string(),
            guidelines: design["guidelines"].as_str().unwrap_or_default().to_string(),
        }
    }

    /// The `review` parameter of `org.setDesignSystem`, or why the form can't be saved. The rules
    /// the organization turned off (`disabled`) are kept as they are.
    pub(crate) fn review(&self, design: &Value) -> Result<Value, String> {
        let grid = match self.grid.trim() {
            "" => None,
            g => Some(g.parse::<f64>().map_err(|_| tr("The spacing grid is a number of pixels.").to_string())?),
        };
        let mut radii = Vec::new();
        for r in self.radii.split(',').map(str::trim).filter(|r| !r.is_empty()) {
            radii.push(r.parse::<f64>().map_err(|_| tr("Corner radii are numbers of pixels, separated by commas.").to_string())?);
        }
        let brand: Vec<&str> = self.brand.split(',').map(str::trim).filter(|b| !b.is_empty()).collect();
        let mut v = json!({"preset": self.preset, "radii": radii, "brand": brand, "disabled": design["review"]["disabled"].as_array().cloned().unwrap_or_default()});
        if let Some(g) = grid {
            v["grid"] = json!(g);
        }
        Ok(v)
    }
}

/// How the Projects folders are ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FolderSort {
    #[default]
    Modified,
    Name,
}

/// What a click asked for, done once the page is drawn (drawing borrows the state).
enum Act {
    Select(String),
    Org(&'static str, Value),
    Invite(Value),
    Project(&'static str, Value),
    Group(&'static str, Value),
    Audit(String),
    /// Ask for a project's files, for its folder's tiles.
    Preview(String),
    /// An `org.*DesignSystem` command; its answer fills the Design system tab (applying says what
    /// it did instead).
    Design(&'static str, Value),
    /// An `org.*Skill*` command; its answer fills the Skills tab (`org.skill` opens one to read,
    /// using one says what it did).
    Skills(&'static str, Value),
    /// Pick a `.skill` file and upload it to the organization.
    UploadSkill(String),
    /// Pick a Kligma file and make it the organization's design system, in a project (org, project).
    UploadDesign(String, String),
}

/// Row heights and the widest the page grows.
const ROW_H: f32 = 52.0;
const HEAD_H: f32 = 32.0;
const MAX_W: f32 = 1040.0;

/// What a page draws: the organizations' state, the page's own, whether a command is on its way,
/// your email address, and what was clicked.
type Draw = fn(&mut Ui, &Tokens, &mut orgs_ui::OrgsUi, &mut OrgPage, bool, &str, &mut Vec<Act>);

/// The Organization section: the organizations you manage on the server for online sharing.
pub(crate) fn section(app: &mut FigApp, ui: &mut Ui, t: &Tokens) {
    page(app, ui, t, tr("Organization"), draw);
}

/// The Projects section: the projects of the organizations you are in, as folders.
pub(crate) fn projects_section(app: &mut FigApp, ui: &mut Ui, t: &Tokens) {
    page(app, ui, t, tr("Projects"), draw_projects);
}

/// A page on the organizations of the server for online sharing: asks for them first, draws with
/// `draw`, then does what was clicked.
fn page(app: &mut FigApp, ui: &mut Ui, t: &Tokens, title: &str, draw: Draw) {
    let Some((server, _)) = account(app) else {
        super::heading(ui, t, title);
        widgets::label(ui, tr("Sign in to the server for online sharing in Preferences to manage your organization."), t.text_secondary);
        return;
    };
    let ctx = ui.ctx().clone();
    if app.ui.orgs.as_ref().is_none_or(|o| o.server != server) {
        crate::dialogs::orgs_start(app, &ctx, &server, false);
    }
    let (waiting, me) = orgs_ui::context(app);
    app.ui.home_view.org_page.loading = app.session.waiting_for("project.files");
    let mut acts = Vec::new();
    {
        let u = &mut app.ui;
        let (Some(state), page) = (u.orgs.as_mut(), &mut u.home_view.org_page) else { return };
        let width = ui.available_width().min(MAX_W);
        ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            draw(ui, t, state, page, waiting, &me, &mut acts);
        });
    }
    apply(app, &ctx, &server, acts);
}

/// Do what was clicked.
fn apply(app: &mut FigApp, ctx: &egui::Context, server: &str, acts: Vec<Act>) {
    for act in acts {
        match act {
            Act::Select(org) => {
                app.ui.home_view.org_page = OrgPage {
                    tab: app.ui.home_view.org_page.tab,
                    as_list: app.ui.home_view.org_page.as_list,
                    sort: app.ui.home_view.org_page.sort,
                    ..OrgPage::default()
                };
                orgs_ui::select(app, ctx, &org);
            }
            Act::Org(cmd, params) => orgs_ui::change(app, ctx, cmd, params),
            Act::Invite(mut params) => {
                let email = params["email"].as_str().unwrap_or_default().to_string();
                params["server"] = json!(server);
                app.run_background(
                    ctx,
                    "org.invite",
                    params,
                    Box::new(move |app, ctx, v| {
                        orgs_ui::shown(app, ctx, v);
                        app.toast(trf("Invitation sent to {email}", &[("email", &email)]));
                    }),
                );
            }
            Act::Project(cmd, params) => orgs_ui::project_change(app, ctx, cmd, params),
            Act::Group(cmd, params) => orgs_ui::group_change(app, ctx, cmd, params),
            Act::Audit(org) => orgs_ui::load_audit(app, ctx, &org),
            Act::Skills(cmd, mut params) => {
                params["server"] = json!(server);
                app.run_background(
                    ctx,
                    cmd,
                    params,
                    Box::new(move |app, _, v| {
                        if cmd == "org.useSkill" {
                            let linked = v["linked"].as_u64().unwrap_or(0).to_string();
                            let name = v["name"].as_str().unwrap_or_default().to_string();
                            app.toast(trf("{name}: {linked} component mappings in this file", &[("name", &name), ("linked", &linked)]));
                            return;
                        }
                        let page = &mut app.ui.home_view.org_page;
                        if page.skills_for.as_deref() != v["org"].as_str() {
                            return;
                        }
                        if cmd == "org.skill" {
                            page.skill_view = Some(v);
                            return;
                        }
                        page.skills = Some(v);
                        if cmd == "org.uploadSkill" {
                            app.toast(tr("Skill uploaded"));
                        }
                    }),
                );
            }
            Act::UploadDesign(org, project) => {
                let server = server.to_string();
                app.pick_open(tr("Upload a Kligma file as the design system"), &["figcraft"], move |app, path| {
                    let params = json!({"org": org, "project": project, "server": server, "path": path.to_string_lossy()});
                    if let Some(v) = app.run("org.uploadDesignSystem", params) {
                        let name = v["name"].as_str().unwrap_or_default().to_string();
                        if v["official"].as_bool().unwrap_or(false) {
                            let page = &mut app.ui.home_view.org_page;
                            if let Some(d) = v.get("designSystem").filter(|d| page.design_for.as_deref() == d["org"].as_str()) {
                                page.design_form = DesignForm::from(d);
                                page.design = Some(d.clone());
                            }
                            app.toast(trf("{name} is the official library now", &[("name", &name)]));
                        } else {
                            app.toast(trf(
                                "{name} is in the project, but has no components, styles or variables to be the official library",
                                &[("name", &name)],
                            ));
                        }
                    }
                });
            }
            Act::UploadSkill(org) => {
                let server = server.to_string();
                app.pick_open(tr("Upload skill"), &["skill", "zip", "md"], move |app, path| {
                    let params = json!({"org": org, "server": server, "path": path.to_string_lossy()});
                    if let Some(v) = app.run("org.uploadSkill", params) {
                        let page = &mut app.ui.home_view.org_page;
                        if page.skills_for.as_deref() == v["org"].as_str() {
                            page.skills = Some(v);
                        }
                        app.toast(tr("Skill uploaded"));
                    }
                });
            }
            Act::Design(cmd, mut params) => {
                params["server"] = json!(server);
                app.run_background(
                    ctx,
                    cmd,
                    params,
                    Box::new(move |app, _, v| {
                        if cmd == "org.applyDesignSystem" {
                            app.toast(applied_note(&v));
                            return;
                        }
                        let page = &mut app.ui.home_view.org_page;
                        if page.design_for.as_deref() == v["org"].as_str() {
                            page.design_form = DesignForm::from(&v);
                            page.design = Some(v);
                        }
                        if cmd == "org.setDesignSystem" {
                            app.toast(tr("Design system saved"));
                        }
                    }),
                );
            }
            Act::Preview(project) => {
                let org = app.ui.orgs.as_ref().and_then(|o| o.selected.clone()).unwrap_or_default();
                let pid = project.clone();
                app.run_background_quiet(
                    ctx,
                    "project.files",
                    json!({"server": server, "org": org, "project": project}),
                    Box::new(move |app, _, v| {
                        let files = v["files"].as_array().cloned().unwrap_or_default();
                        app.ui.home_view.org_page.previews.insert(pid, files);
                    }),
                );
            }
        }
    }
}

/// The organizations a page lists: those where `keep` holds for your role, else every one; and
/// the shown one moved onto the first of them when it isn't one.
fn listed<'a>(state: &orgs_ui::OrgsUi, orgs: &'a [Value], keep: impl Fn(Role) -> bool, acts: &mut Vec<Act>) -> Vec<&'a Value> {
    let mut listed: Vec<&Value> = orgs.iter().filter(|o| keep(role_of(o))).collect();
    if listed.is_empty() {
        listed = orgs.iter().collect();
    }
    if let Some(first) = listed.first()
        && !listed.iter().any(|o| o["org"].as_str() == state.selected.as_deref())
        && let Some(id) = first["org"].as_str()
    {
        acts.push(Act::Select(id.to_string()));
    }
    listed
}

/// A switcher between the organizations listed, when there are several.
fn org_switcher(ui: &mut Ui, listed: &[&Value], shown: &str, acts: &mut Vec<Act>) {
    if listed.len() < 2 {
        return;
    }
    let resp = widgets::dropdown(ui, shown, 200.0, None);
    crate::right::menu_popup(&resp).show(|ui| {
        for o in listed {
            if crate::right::menu_item(ui, o["name"].as_str().unwrap_or_default(), "") {
                if let Some(id) = o["org"].as_str() {
                    acts.push(Act::Select(id.to_string()));
                }
                ui.close();
            }
        }
    });
}

/// The Projects page: the organization's mark and name, then its projects as folders.
fn draw_projects(ui: &mut Ui, t: &Tokens, state: &mut orgs_ui::OrgsUi, page: &mut OrgPage, waiting: bool, _me: &str, acts: &mut Vec<Act>) {
    let orgs = state.orgs.clone().unwrap_or_default();
    let listed = listed(state, &orgs, |r| r != Role::Guest, acts);
    let detail = state.detail.clone().filter(|d| d["org"].as_str() == state.selected.as_deref());
    let Some(d) = detail else {
        super::heading(ui, t, tr("Projects"));
        let say = if state.orgs.as_ref().is_some_and(Vec::is_empty) { tr("You aren't in an organization yet.") } else { tr("Asking the server…") };
        widgets::label(ui, say, t.text_secondary);
        return;
    };
    let mine = role_of(&d);
    let name = d["name"].as_str().unwrap_or_default().to_string();
    let org = d["org"].as_str().unwrap_or_default().to_string();
    // The organization's mark: its initial on a rounded square in its colour.
    ui.horizontal(|ui| {
        let (mark, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
        let fill = crate::canvas::comments::author_color(&org);
        ui.painter().rect_filled(mark, CornerRadius::same(8), fill);
        let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        ui.painter().text(mark.center(), egui::Align2::CENTER_CENTER, initial, semibold(17.0), crate::live::text_on(fill));
        ui.add_space(6.0);
        ui.label(RichText::new(&name).font(semibold(20.0)).color(t.text));
        ui.add_space(6.0);
        tag(ui, t, &role_label(mine));
        ui.add_space(6.0);
        org_switcher(ui, &listed, &name, acts);
    });
    ui.add_space(20.0);
    projects_tab(ui, t, state, page, &org, mine, waiting, acts);
}

/// The role in an `org.list` or `org.info` entry.
fn role_of(v: &Value) -> Role {
    v["role"].as_str().and_then(Role::parse).unwrap_or(Role::Guest)
}

fn manages(r: Role) -> bool {
    matches!(r, Role::Owner | Role::Admin)
}

fn draw(ui: &mut Ui, t: &Tokens, state: &mut orgs_ui::OrgsUi, page: &mut OrgPage, waiting: bool, me: &str, acts: &mut Vec<Act>) {
    let orgs = state.orgs.clone().unwrap_or_default();
    // The ones you manage; the page shows another only when you manage none.
    let listed = listed(state, &orgs, manages, acts);
    let detail = state.detail.clone().filter(|d| d["org"].as_str() == state.selected.as_deref());
    let mine = detail.as_ref().map_or(Role::Guest, role_of);
    let org = detail.as_ref().and_then(|d| d["org"].as_str()).unwrap_or_default().to_string();
    let people: Vec<Value> = detail.as_ref().and_then(|d| d["people"].as_array().cloned()).unwrap_or_default();

    // Header: the page and the organization on the left, the primary action on the right.
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Organization")).font(semibold(18.0)).color(t.text));
        ui.add_space(8.0);
        org_switcher(ui, &listed, detail.as_ref().and_then(|d| d["name"].as_str()).unwrap_or_default(), acts);
        if manages(mine) {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let resp = widgets::button(ui, tr("Invite people"), true, !waiting);
                if resp.clicked() {
                    page.inviting = !page.inviting;
                    page.focus_invite = page.inviting;
                }
            });
        }
    });
    ui.add_space(4.0);
    match &detail {
        None if state.orgs.as_ref().is_some_and(Vec::is_empty) => {
            widgets::label(ui, tr("You aren't in an organization yet."), t.text_secondary);
            return;
        }
        None => {
            widgets::label(ui, tr("Asking the server…"), t.text_secondary);
            return;
        }
        Some(d) => {
            let count = crate::i18n::trn("{n} people", people.len(), &[]);
            let line = trf(
                "{org} · {people} · your role: {role}",
                &[("org", &d["name"].as_str().unwrap_or_default()), ("people", &count), ("role", &role_label(mine))],
            );
            widgets::label(ui, &line, t.text_secondary);
        }
    }
    ui.add_space(16.0);
    if page.inviting && manages(mine) {
        invite_form(ui, t, state, page, mine, &org, waiting, acts);
        ui.add_space(16.0);
    }
    tabs(ui, t, page);
    ui.add_space(16.0);
    match page.tab {
        OrgTab::People => people_tab(ui, t, page, &org, &people, mine, me, waiting, acts),
        OrgTab::Groups => groups_tab(ui, t, state, &org, &people, mine, waiting, acts),
        OrgTab::DesignSystem => design_tab(ui, t, page, state.projects.as_deref().unwrap_or_default(), &org, waiting, acts),
        OrgTab::Skills => skills_tab(ui, t, page, &org, waiting, acts),
        OrgTab::Activity => activity_tab(ui, t, state, page, &org, &people, acts),
        OrgTab::Settings => settings_tab(ui, t, page, &org, detail.as_ref(), mine, waiting, acts),
    }
    if waiting {
        ui.add_space(8.0);
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
    }
}

/// The invite form: an email address and a role, sent with one button. Escape closes it.
#[allow(clippy::too_many_arguments)]
fn invite_form(ui: &mut Ui, t: &Tokens, state: &mut orgs_ui::OrgsUi, page: &mut OrgPage, mine: Role, org: &str, waiting: bool, acts: &mut Vec<Act>) {
    egui::Frame::NONE.fill(t.panel).stroke(Stroke::new(1.0, t.border)).corner_radius(CornerRadius::same(8)).inner_margin(16).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(tr("Invite people")).font(semibold(13.0)).color(t.text));
        ui.add_space(4.0);
        widgets::label(ui, tr("They join the organization the first time they sign in with that address."), t.text_secondary);
        ui.add_space(10.0);
        let mut send = false;
        ui.horizontal(|ui| {
            let resp = widgets::text_input(ui, Id::unique("org_invite_email"), &mut state.invite_email, 280.0, tr("name@company.com"));
            a11y::text(&resp, tr("Email address to invite"), &state.invite_email);
            if page.focus_invite {
                resp.request_focus();
                page.focus_invite = false;
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                send = true;
            }
            if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                page.inviting = false;
            }
            let role = widgets::dropdown(ui, &role_label(state.invite_role), 120.0, None);
            crate::right::menu_popup(&role).show(|ui| {
                for r in Role::ALL.into_iter().filter(|r| *r != Role::Owner || mine == Role::Owner) {
                    if crate::right::menu_item(ui, &role_label(r), "") {
                        state.invite_role = r;
                        ui.close();
                    }
                }
            });
            let email = state.invite_email.trim().to_string();
            let ok = email.contains('@') && !waiting;
            if widgets::button(ui, tr("Send invitation"), true, ok).clicked() {
                send = true;
            }
            if widgets::button(ui, tr("Cancel"), false, true).clicked() {
                page.inviting = false;
            }
        });
        let email = state.invite_email.trim().to_string();
        if send && email.contains('@') && !waiting {
            acts.push(Act::Invite(json!({"org": org, "email": email, "role": state.invite_role.id()})));
            state.invite_email.clear();
            page.focus_invite = true;
        }
    });
}

/// The tab row: a tab list, each tab a tab node, the chosen one underlined.
fn tabs(ui: &mut Ui, t: &Tokens, page: &mut OrgPage) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().line_segment([pos2(row.min.x, row.max.y - 0.5), pos2(row.max.x, row.max.y - 0.5)], Stroke::new(1.0, t.border));
    let mut x = row.min.x;
    for (tab, label) in OrgTab::ALL {
        let text = tr(label);
        let galley = ui.painter().layout_no_wrap(text.to_string(), regular(13.0), t.text);
        let r = Rect::from_min_size(pos2(x, row.min.y), vec2(galley.size().x + 24.0, row.height()));
        let resp = ui.interact(r, Id::unique(("org_tab", label)), Sense::click());
        let on = page.tab == tab;
        a11y::tab(&resp, text, on);
        if resp.hovered() && !on {
            ui.painter().rect_filled(r.shrink2(vec2(2.0, 4.0)), CornerRadius::same(5), t.hover);
        }
        let ink = if on { t.text } else { t.text_secondary };
        ui.painter().galley(pos2(r.min.x + 12.0, r.center().y - galley.size().y / 2.0), galley, ink);
        if on {
            ui.painter().rect_filled(
                Rect::from_min_max(pos2(r.min.x + 8.0, r.max.y - 2.0), pos2(r.max.x - 8.0, r.max.y)),
                CornerRadius::same(1),
                crate::theme::ACCENT,
            );
        }
        focus_ring(ui, t, r.shrink(2.0), &resp, 5);
        if resp.clicked() {
            page.tab = tab;
        }
        x = r.max.x + 4.0;
    }
}

/// A small rounded tag after a name ("You", "Pending").
fn tag(ui: &mut Ui, t: &Tokens, text: &str) {
    egui::Frame::NONE
        .stroke(Stroke::new(1.0, t.border_strong))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(regular(10.0)).color(t.text_secondary));
        });
}

/// A person's avatar: their initials in their colour (the colour comment authors get).
fn avatar(ui: &Ui, center: egui::Pos2, r: f32, name: &str, email: &str) {
    crate::live::avatar(ui.painter(), center, r, name, crate::canvas::comments::author_color(email));
}

/// The column starts of a table `width` wide, as fractions.
fn columns(rect: Rect, at: &[f32]) -> Vec<f32> {
    at.iter().map(|f| rect.min.x + rect.width() * f).collect()
}

/// A table's header row: `labels` at the columns `at`.
fn header(ui: &mut Ui, t: &Tokens, labels: &[&str], at: &[f32]) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEAD_H), Sense::hover());
    let xs = columns(r, at);
    for (label, x) in labels.iter().zip(xs) {
        let cell = Rect::from_min_max(pos2(x + 12.0, r.min.y), pos2(r.max.x, r.max.y));
        ui.scope_builder(UiBuilder::new().max_rect(cell).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.label(RichText::new(*label).font(semibold(11.0)).color(t.text_secondary));
        });
    }
    ui.painter().line_segment([pos2(r.min.x, r.max.y - 0.5), pos2(r.max.x, r.max.y - 0.5)], Stroke::new(1.0, t.border));
}

/// A table row's frame: its rect (lit on hover) and the line under it.
fn row(ui: &mut Ui, t: &Tokens, h: f32) -> Rect {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    if resp.hovered() {
        ui.painter().rect_filled(r, CornerRadius::same(4), t.hover);
    }
    ui.painter().line_segment([pos2(r.min.x, r.max.y - 0.5), pos2(r.max.x, r.max.y - 0.5)], Stroke::new(1.0, t.border));
    r
}

/// `add` laid out left to right, vertically centred, in the cell from `x0` to `x1` of `r`.
fn cell<R>(ui: &mut Ui, r: Rect, x0: f32, x1: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let rect = Rect::from_min_max(pos2(x0 + 12.0, r.min.y), pos2(x1 - 8.0, r.max.y));
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)), add).inner
}

/// The day `at` (seconds) fell on, or "—" when not known.
fn day(at: u64) -> String {
    if at == 0 {
        return "—".into();
    }
    let full = figcraft_engine::live::utc_date(at);
    full.split_once(' ').map_or(full.clone(), |(d, _)| d.to_string())
}

/// The date and time `at` (seconds), for a hover.
fn date(at: u64) -> String {
    if at == 0 { "—".into() } else { figcraft_engine::live::utc_date(at) }
}

#[allow(clippy::too_many_arguments)]
fn people_tab(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, org: &str, people: &[Value], mine: Role, me: &str, waiting: bool, acts: &mut Vec<Act>) {
    // Search and the role filter.
    ui.horizontal(|ui| {
        let (field, _) = ui.allocate_exact_size(vec2(260.0, widgets::FIELD_H), Sense::hover());
        let resp = widgets::search_box(ui, field, Id::unique("org_people_search"), &mut page.query, tr("Search people"));
        a11y::text(&resp, tr("Search people"), &page.query);
        if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            page.query.clear();
        }
        let shown = match page.role {
            Some(r) => trf("Role: {role}", &[("role", &role_label(r))]),
            None => tr("Role: all").to_string(),
        };
        let resp = widgets::dropdown(ui, &shown, 150.0, None);
        crate::right::menu_popup(&resp).show(|ui| {
            if crate::right::menu_item(ui, tr("All roles"), "") {
                page.role = None;
                ui.close();
            }
            for r in Role::ALL {
                if crate::right::menu_item(ui, &role_label(r), "") {
                    page.role = Some(r);
                    ui.close();
                }
            }
        });
    });
    ui.add_space(12.0);
    let at = [0.0, 0.52, 0.74, 0.95];
    header(ui, t, &[tr("Name"), tr("Role"), tr("Added")], &at);
    let query = page.query.trim().to_lowercase();
    let mut count = 0;
    for p in people {
        let email = p["email"].as_str().unwrap_or_default().to_string();
        let name = p["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&email).to_string();
        let role = role_of(p);
        if page.role.is_some_and(|r| r != role)
            || !(query.is_empty() || name.to_lowercase().contains(&query) || email.to_lowercase().contains(&query))
        {
            continue;
        }
        count += 1;
        let r = row(ui, t, ROW_H);
        let xs = columns(r, &at);
        avatar(ui, pos2(xs[0] + 28.0, r.center().y), 14.0, &name, &email);
        cell(ui, r, xs[0] + 36.0, xs[1], |ui| {
            ui.vertical(|ui| {
                ui.add_space(if name != email { (ROW_H - 34.0) / 2.0 } else { (ROW_H - 18.0) / 2.0 });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&name).font(semibold(12.0)).color(t.text));
                    if email.eq_ignore_ascii_case(me) {
                        tag(ui, t, tr("You"));
                    }
                    if p["pending"] == true {
                        tag(ui, t, tr("Pending"));
                    }
                });
                if name != email {
                    ui.label(RichText::new(&email).font(regular(11.0)).color(t.text_secondary));
                }
            });
        });
        // An owner manages everyone; an admin everyone but owners, and makes no owners. Nobody
        // changes their own role here.
        let can = manages(mine) && (mine == Role::Owner || role != Role::Owner) && !email.eq_ignore_ascii_case(me);
        cell(ui, r, xs[1], xs[2], |ui| {
            if can {
                let resp = widgets::dropdown(ui, &role_label(role), 120.0, None);
                crate::right::menu_popup(&resp).show(|ui| {
                    for nr in Role::ALL.into_iter().filter(|nr| *nr != Role::Owner || mine == Role::Owner) {
                        if crate::right::menu_item(ui, &role_label(nr), "") {
                            if nr != role && !waiting {
                                acts.push(Act::Org("org.setRole", json!({"org": org, "email": email, "role": nr.id()})));
                            }
                            ui.close();
                        }
                    }
                });
            } else {
                ui.label(RichText::new(role_label(role)).font(regular(12.0)).color(t.text));
            }
        });
        cell(ui, r, xs[2], xs[3], |ui| {
            let at = p["added"].as_u64().unwrap_or_default();
            ui.label(RichText::new(day(at)).font(regular(12.0)).color(t.text_secondary)).on_hover_text(date(at));
        });
        if can {
            let more = Rect::from_center_size(pos2(r.max.x - 20.0, r.center().y), vec2(28.0, 28.0));
            let tip = trf("Actions for {name}", &[("name", &name)]);
            let resp = ui.interact(more, Id::unique(("org_person_more", &email)), Sense::click()).on_hover_text(&tip);
            a11y::menu_button(&resp, &tip, a11y::menu_open(&resp));
            if resp.hovered() {
                ui.painter().rect_filled(more, CornerRadius::same(5), t.pressed);
            }
            icons::paint(ui.painter(), widgets::icon_glyph_rect(more), Icon::Dots, t.icon);
            focus_ring(ui, t, more, &resp, 5);
            crate::right::menu_popup(&resp).width(220.0).show(|ui| {
                if crate::right::menu_item(ui, tr("Remove from organization"), "") {
                    if !waiting {
                        acts.push(Act::Org("org.remove", json!({"org": org, "email": email})));
                    }
                    ui.close();
                }
            });
        }
    }
    if count == 0 {
        ui.add_space(16.0);
        widgets::label(ui, tr("No one matches."), t.text_secondary);
    }
}

#[allow(clippy::too_many_arguments)]
fn groups_tab(ui: &mut Ui, t: &Tokens, state: &mut orgs_ui::OrgsUi, org: &str, people: &[Value], mine: Role, waiting: bool, acts: &mut Vec<Act>) {
    let name_of = |email: &str| {
        people
            .iter()
            .find(|p| p["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(email)))
            .and_then(|p| p["name"].as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(email)
            .to_string()
    };
    if manages(mine) {
        ui.horizontal(|ui| {
            let resp = widgets::text_input(ui, Id::unique("org_new_group_home"), &mut state.new_group, 260.0, tr("New group name"));
            a11y::text(&resp, tr("New group name"), &state.new_group);
            let name = state.new_group.trim().to_string();
            if widgets::button(ui, tr("Create group"), false, !name.is_empty() && !waiting).clicked() {
                acts.push(Act::Group("group.create", json!({"org": org, "name": name})));
                state.new_group.clear();
            }
        });
        ui.add_space(12.0);
    }
    let Some(groups) = state.groups.clone() else {
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        return;
    };
    if groups.is_empty() {
        widgets::label(ui, tr("No groups yet. A group shares files with several people at once."), t.text_secondary);
        return;
    }
    for g in groups {
        let id = g["id"].as_str().unwrap_or_default().to_string();
        let gname = g["name"].as_str().unwrap_or_default().to_string();
        let members: Vec<String> = g["members"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        egui::Frame::NONE.stroke(Stroke::new(1.0, t.border)).corner_radius(CornerRadius::same(8)).inner_margin(14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&gname).font(semibold(13.0)).color(t.text));
                ui.label(RichText::new(crate::i18n::trn("{n} people", members.len(), &[])).font(regular(11.0)).color(t.text_secondary));
            });
            ui.add_space(8.0);
            // The members' avatars, overlapping a little.
            if !members.is_empty() {
                let (r, _) = ui.allocate_exact_size(vec2(22.0 * members.len().min(8) as f32 + 8.0, 28.0), Sense::hover());
                for (i, m) in members.iter().take(8).enumerate() {
                    let c = pos2(r.min.x + 14.0 + 22.0 * i as f32, r.center().y);
                    ui.painter().circle_filled(c, 13.5, t.bg);
                    avatar(ui, c, 12.0, &name_of(m), m);
                }
                ui.add_space(6.0);
            }
            if manages(mine) {
                ui.horizontal(|ui| {
                    let shown = state.group_edit.get(&id).cloned().unwrap_or_else(|| members.join(", "));
                    let label = trf("Members of {group}", &[("group", &gname)]);
                    if let Some(v) = widgets::text_field_named(ui, Id::unique(("group_members_home", id.as_str())), &shown, 420.0, &label) {
                        state.group_edit.insert(id.clone(), v);
                    }
                    if widgets::button(ui, tr("Save"), false, state.group_edit.contains_key(&id) && !waiting).clicked() {
                        let emails: Vec<String> = shown.split([',', ' ', ';']).map(str::trim).filter(|e| !e.is_empty()).map(str::to_string).collect();
                        acts.push(Act::Group("group.setMembers", json!({"org": org, "group": id, "emails": emails})));
                    }
                    if widgets::button(ui, tr("Delete group"), false, !waiting).clicked() {
                        acts.push(Act::Group("group.delete", json!({"org": org, "group": id})));
                    }
                });
            } else {
                widgets::label(ui, &members.join(", "), t.text_secondary);
            }
        });
        ui.add_space(10.0);
    }
}

/// When a file or folder last changed, in words ("Updated 3d ago").
fn updated(at: u64) -> String {
    let ago = crate::canvas::comments::ago(at);
    if at == 0 || ago.is_empty() {
        String::new()
    } else if ago == tr("now") {
        tr("Updated just now").to_string()
    } else {
        trf("Updated {ago} ago", &[("ago", &ago)])
    }
}

/// The latest change among `files` (their `updated`, else `created`).
fn last_change(files: &[Value]) -> u64 {
    files.iter().map(|f| f["updated"].as_u64().or_else(|| f["created"].as_u64()).unwrap_or_default()).max().unwrap_or_default()
}

/// A file's tile: a sheet with a page mark and the file's name (the server keeps no previews).
fn tile(ui: &Ui, t: &Tokens, r: Rect, name: Option<&str>) {
    let painter = ui.painter();
    match name {
        Some(name) => {
            painter.rect_filled(r, CornerRadius::same(6), t.field);
            painter.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
            let mark = Rect::from_center_size(pos2(r.center().x, r.center().y - 6.0), vec2(14.0, 14.0));
            icons::paint(painter, mark, Icon::Page, t.icon_secondary);
            let shown = widgets::elide_font(ui, name, r.width() - 10.0, regular(9.0));
            painter.text(pos2(r.center().x, r.max.y - 9.0), egui::Align2::CENTER_CENTER, shown, regular(9.0), t.text_secondary);
        }
        // An empty place: just its outline.
        None => {
            painter.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
        }
    }
}

/// The cards' grid: how many fit in a row `width` wide, and each card's width.
fn grid(width: f32, min_w: f32, gap: f32) -> (usize, f32) {
    let n = (((width + gap) / (min_w + gap)).floor() as usize).max(1);
    (n, (width - gap * (n - 1) as f32) / n as f32)
}

#[allow(clippy::too_many_arguments)]
fn projects_tab(ui: &mut Ui, t: &Tokens, state: &mut orgs_ui::OrgsUi, page: &mut OrgPage, org: &str, mine: Role, waiting: bool, acts: &mut Vec<Act>) {
    // Another organization's folders: forget the last one's.
    if page.previews_org != org {
        if !page.previews_org.is_empty() {
            page.previews.clear();
            page.previewed.clear();
            page.folder = None;
        }
        page.previews_org = org.to_string();
    }
    let Some(projects) = state.projects.clone() else {
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        return;
    };
    // Each folder's files, one request at a time (a second one would replace the first).
    let stale = projects.iter().find_map(|p| {
        let id = p["project"].as_str()?;
        let count = p["files"].as_u64().unwrap_or_default();
        (page.previewed.get(id) != Some(&count)).then(|| (id.to_string(), count))
    });
    if let Some((id, count)) = stale.filter(|_| !page.loading) {
        page.previewed.insert(id.clone(), count);
        acts.push(Act::Preview(id));
    }
    if let Some(open) = page.folder.clone() {
        match projects.iter().find(|p| p["project"].as_str() == Some(open.as_str())) {
            Some(p) => return folder_view(ui, t, page, org, p, mine, waiting, acts),
            None => page.folder = None,
        }
    }
    // The toolbar: a new project on the left; order and view on the right.
    ui.horizontal(|ui| {
        if mine != Role::Guest {
            let resp = widgets::text_input(ui, Id::unique("org_new_project_home"), &mut state.new_project, 240.0, tr("New project name"));
            a11y::text(&resp, tr("New project name"), &state.new_project);
            let name = state.new_project.trim().to_string();
            let make = widgets::button(ui, tr("New project"), true, !name.is_empty() && !waiting).clicked()
                || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !name.is_empty() && !waiting);
            if make {
                acts.push(Act::Project("project.create", json!({"org": org, "name": name})));
                state.new_project.clear();
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let list = widgets::segmented(
                ui,
                &[(Icon::ViewGrid, tr("Show as folders")), (Icon::ViewList, tr("Show as a list"))],
                Some(usize::from(page.as_list)),
                28.0,
            );
            if let Some(i) = list {
                page.as_list = i == 1;
            }
            let label = match page.sort {
                FolderSort::Modified => tr("Last modified"),
                FolderSort::Name => tr("Name"),
            };
            let resp = widgets::dropdown(ui, label, 150.0, None);
            crate::right::menu_popup(&resp).show(|ui| {
                for (s, l) in [(FolderSort::Modified, tr("Last modified")), (FolderSort::Name, tr("Name"))] {
                    if crate::right::menu_item(ui, l, "") {
                        page.sort = s;
                        ui.close();
                    }
                }
            });
        });
    });
    ui.add_space(16.0);
    if projects.is_empty() {
        widgets::label(
            ui,
            tr("No projects yet. A project groups the organization's files and says what members may do with them."),
            t.text_secondary,
        );
        return;
    }
    let mut folders: Vec<(Value, Vec<Value>, u64)> = projects
        .into_iter()
        .map(|p| {
            let files = p["project"].as_str().and_then(|id| page.previews.get(id)).cloned().unwrap_or_default();
            let last = last_change(&files).max(p["created"].as_u64().unwrap_or_default());
            (p, files, last)
        })
        .collect();
    match page.sort {
        FolderSort::Modified => folders.sort_by_key(|f| std::cmp::Reverse(f.2)),
        FolderSort::Name => folders.sort_by_key(|f| f.0["name"].as_str().unwrap_or_default().to_lowercase()),
    }
    if page.as_list {
        let at = [0.0, 0.5, 0.72, 0.86];
        header(ui, t, &[tr("Project"), tr("Members can"), tr("Files"), tr("Last modified")], &at);
        for (p, files, last) in &folders {
            let id = p["project"].as_str().unwrap_or_default().to_string();
            let name = p["name"].as_str().unwrap_or_default();
            let r = row(ui, t, 44.0);
            let resp = ui.interact(r, Id::unique(("org_folder_row", &id)), Sense::click());
            a11y::named_button(&resp, name);
            focus_ring(ui, t, r, &resp, 4);
            let xs = columns(r, &at);
            icons::paint(ui.painter(), Rect::from_center_size(pos2(xs[0] + 20.0, r.center().y), vec2(16.0, 16.0)), Icon::Folder, t.icon_secondary);
            cell(ui, r, xs[0] + 22.0, xs[1], |ui| {
                ui.label(RichText::new(name).font(semibold(12.0)).color(t.text));
            });
            cell(ui, r, xs[1], xs[2], |ui| {
                ui.label(RichText::new(access_label(p["access"].as_str().unwrap_or("edit"))).font(regular(12.0)).color(t.text_secondary));
            });
            cell(ui, r, xs[2], xs[3], |ui| {
                let n = p["files"].as_u64().unwrap_or(files.len() as u64);
                ui.label(RichText::new(n.to_string()).font(regular(12.0)).color(t.text_secondary));
            });
            cell(ui, r, xs[3], r.max.x, |ui| {
                ui.label(RichText::new(updated(*last)).font(regular(12.0)).color(t.text_secondary));
            });
            if resp.clicked() {
                page.folder = Some(id);
            }
        }
        return;
    }
    // Folders as cards: three of the folder's files on top, then its name and last change.
    const GAP: f32 = 16.0;
    let (per_row, card_w) = grid(ui.available_width(), 240.0, GAP);
    for chunk in folders.chunks(per_row) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (p, files, last) in chunk {
                let id = p["project"].as_str().unwrap_or_default().to_string();
                let name = p["name"].as_str().unwrap_or_default().to_string();
                let (r, resp) = ui.allocate_exact_size(vec2(card_w, 128.0), Sense::click());
                a11y::named_button(&resp, &name);
                let fill = if resp.hovered() { t.hover } else { t.panel };
                ui.painter().rect_filled(r, CornerRadius::same(10), fill);
                ui.painter().rect_stroke(r, CornerRadius::same(10), Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
                focus_ring(ui, t, r, &resp, 10);
                let tiles = Rect::from_min_max(r.min + vec2(14.0, 14.0), pos2(r.max.x - 14.0, r.min.y + 66.0));
                let tw = (tiles.width() - 16.0) / 3.0;
                for i in 0..3 {
                    let tr_ = Rect::from_min_size(pos2(tiles.min.x + i as f32 * (tw + 8.0), tiles.min.y), vec2(tw, tiles.height()));
                    tile(ui, t, tr_, files.get(i).and_then(|f| f["name"].as_str()));
                }
                let icon = Rect::from_min_size(pos2(r.min.x + 14.0, r.max.y - 46.0), vec2(20.0, 20.0));
                icons::paint(ui.painter(), icon, Icon::Folder, t.icon_secondary);
                let text_x = icon.max.x + 10.0;
                let shown = widgets::elide_font(ui, &name, r.max.x - text_x - 14.0, semibold(12.0));
                ui.painter().text(pos2(text_x, r.max.y - 44.0), egui::Align2::LEFT_TOP, shown, semibold(12.0), t.text);
                let n = p["files"].as_u64().unwrap_or(files.len() as u64) as usize;
                let detail =
                    if n == 0 { tr("No files yet").to_string() } else { format!("{} · {}", crate::i18n::trn("{n} files", n, &[]), updated(*last)) };
                ui.painter().text(pos2(text_x, r.max.y - 26.0), egui::Align2::LEFT_TOP, detail, regular(11.0), t.text_secondary);
                if resp.clicked() {
                    page.folder = Some(id);
                }
            }
        });
        ui.add_space(GAP);
    }
}

/// An open folder: the way back, its name and members' access, then its files as cards that open
/// the file.
#[allow(clippy::too_many_arguments)]
fn folder_view(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, org: &str, p: &Value, mine: Role, waiting: bool, acts: &mut Vec<Act>) {
    let id = p["project"].as_str().unwrap_or_default().to_string();
    let name = p["name"].as_str().unwrap_or_default().to_string();
    let access = p["access"].as_str().unwrap_or("edit").to_string();
    ui.horizontal(|ui| {
        if widgets::icon_button(ui, Icon::ChevronLeft, tr("Back to projects")) {
            page.folder = None;
        }
        let back = ui.add(egui::Label::new(RichText::new(tr("Projects")).font(regular(13.0)).color(t.text_secondary)).sense(Sense::click()));
        if back.clicked() {
            page.folder = None;
        }
        ui.label(RichText::new("›").font(regular(13.0)).color(t.text_tertiary));
        icons::paint(ui.painter(), Rect::from_center_size(ui.cursor().min + vec2(9.0, 10.0), vec2(16.0, 16.0)), Icon::Folder, t.icon_secondary);
        ui.add_space(20.0);
        ui.label(RichText::new(&name).font(semibold(14.0)).color(t.text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if manages(mine) {
                let resp = widgets::dropdown(ui, &access_label(&access), 140.0, None);
                crate::right::menu_popup(&resp).show(|ui| {
                    for a in ["edit", "comment", "view", "none"] {
                        if crate::right::menu_item(ui, &access_label(a), "") {
                            if a != access && !waiting {
                                acts.push(Act::Project("project.update", json!({"org": org, "project": id, "access": a})));
                            }
                            ui.close();
                        }
                    }
                });
                ui.label(RichText::new(tr("Members can")).font(regular(12.0)).color(t.text_secondary));
            }
        });
    });
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !crate::a11y::field_focused(ui.ctx()) {
        page.folder = None;
    }
    ui.add_space(12.0);
    // A new file, made on the server in this project and opened live (online first).
    if mine != Role::Guest {
        ui.horizontal(|ui| {
            let resp = widgets::text_input(ui, Id::unique("org_new_file_home"), &mut page.new_file, 240.0, tr("New file name"));
            a11y::text(&resp, tr("New file name"), &page.new_file);
            let make = widgets::button(ui, tr("New file"), true, !waiting).clicked()
                || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !waiting);
            if make {
                let name = page.new_file.trim().to_string();
                acts.push(Act::Project("project.newFile", json!({"org": org, "project": id, "name": name})));
                page.new_file.clear();
            }
        });
    }
    ui.add_space(16.0);
    let files = page.previews.get(&id).cloned().unwrap_or_default();
    if files.is_empty() {
        let n = p["files"].as_u64().unwrap_or_default();
        let say = if n > 0 { tr("Asking the server…") } else { tr("This project has no files yet. Make one with New file.") };
        widgets::label(ui, say, t.text_secondary);
        return;
    }
    const GAP: f32 = 16.0;
    let (per_row, card_w) = grid(ui.available_width(), 200.0, GAP);
    for chunk in files.chunks(per_row) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for f in chunk {
                let file = f["file"].as_str().unwrap_or_default().to_string();
                let fname = f["name"].as_str().unwrap_or_default().to_string();
                let (r, resp) = ui.allocate_exact_size(vec2(card_w, 150.0), Sense::click());
                a11y::named_button(&resp, &fname);
                let resp = resp.on_hover_text(tr("Open"));
                ui.painter().rect_filled(r, CornerRadius::same(10), if resp.hovered() { t.hover } else { t.panel });
                ui.painter().rect_stroke(r, CornerRadius::same(10), Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
                focus_ring(ui, t, r, &resp, 10);
                let preview = Rect::from_min_max(r.min + vec2(12.0, 12.0), pos2(r.max.x - 12.0, r.max.y - 52.0));
                ui.painter().rect_filled(preview, CornerRadius::same(6), t.field);
                icons::paint(ui.painter(), Rect::from_center_size(preview.center(), vec2(22.0, 22.0)), Icon::Page, t.icon_secondary);
                let shown = widgets::elide_font(ui, &fname, r.width() - 24.0, semibold(12.0));
                ui.painter().text(pos2(r.min.x + 12.0, r.max.y - 42.0), egui::Align2::LEFT_TOP, shown, semibold(12.0), t.text);
                let at = f["updated"].as_u64().or_else(|| f["created"].as_u64()).unwrap_or_default();
                ui.painter().text(pos2(r.min.x + 12.0, r.max.y - 24.0), egui::Align2::LEFT_TOP, updated(at), regular(11.0), t.text_secondary);
                if resp.clicked() && !waiting {
                    acts.push(Act::Project("project.open", json!({"file": file, "org": org})));
                }
            }
        });
        ui.add_space(GAP);
    }
}

/// One activity entry in words: who did what, with names in place of ids.
fn sentence(e: &Value, people: &[Value], groups: &[Value], projects: &[Value]) -> String {
    let who = |email: &str| {
        people
            .iter()
            .find(|p| p["email"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(email)))
            .and_then(|p| p["name"].as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(email)
            .to_string()
    };
    let group = |id: &str| groups.iter().find(|g| g["id"].as_str() == Some(id)).and_then(|g| g["name"].as_str()).unwrap_or(id).to_string();
    let project = |id: &str| projects.iter().find(|p| p["project"].as_str() == Some(id)).and_then(|p| p["name"].as_str()).unwrap_or(id).to_string();
    let by = who(e["by"].as_str().unwrap_or_default());
    let detail = e["detail"].as_str().unwrap_or_default();
    let (first, rest) = detail.split_once(' ').unwrap_or((detail, ""));
    let role = |id: &str| Role::parse(id).map(role_label).unwrap_or_default();
    let by = by.as_str();
    match e["action"].as_str().unwrap_or_default() {
        "createOrg" => trf("{by} created the organization {name}", &[("by", &by), ("name", &detail)]),
        "renameOrg" => trf("{by} renamed the organization to {name}", &[("by", &by), ("name", &detail)]),
        "invite" => trf("{by} invited {email} as {role}", &[("by", &by), ("email", &first), ("role", &role(rest))]),
        "setRole" => trf("{by} made {email} {role}", &[("by", &by), ("email", &first), ("role", &role(rest))]),
        "removeMember" => trf("{by} removed {email}", &[("by", &by), ("email", &detail)]),
        "createProject" => {
            let name = detail.rsplit_once(' ').map_or(detail, |(n, _)| n);
            trf("{by} created the project {name}", &[("by", &by), ("name", &name)])
        }
        "updateProject" => trf("{by} changed the project {name}", &[("by", &by), ("name", &project(first))]),
        "deleteProject" => trf("{by} deleted a project", &[("by", &by)]),
        "createGroup" => trf("{by} created the group {name}", &[("by", &by), ("name", &detail)]),
        "setGroupMembers" => trf("{by} changed who is in {group}", &[("by", &by), ("group", &group(first))]),
        "deleteGroup" => trf("{by} deleted a group", &[("by", &by)]),
        "moveFile" if detail.is_empty() => trf("{by} took a file out of its project", &[("by", &by)]),
        "moveFile" => trf("{by} moved a file into {project}", &[("by", &by), ("project", &project(detail))]),
        "shareWith" => trf("{by} shared a file with {email}", &[("by", &by), ("email", &first)]),
        "shareWithGroup" => trf("{by} shared a file with {group}", &[("by", &by), ("group", &group(first))]),
        "setGeneralAccess" => trf("{by} changed who can open a file", &[("by", &by)]),
        "transferFile" => trf("{by} gave a file to {email}", &[("by", &by), ("email", &detail)]),
        "rename" => trf("{by} renamed a file to {name}", &[("by", &by), ("name", &detail)]),
        "remove" => trf("{by} removed a file", &[("by", &by)]),
        "createLink" | "revoke" => trf("{by} changed a file's links", &[("by", &by)]),
        other => format!("{by} · {other}"),
    }
}

fn activity_tab(ui: &mut Ui, t: &Tokens, state: &mut orgs_ui::OrgsUi, page: &mut OrgPage, org: &str, people: &[Value], acts: &mut Vec<Act>) {
    if page.audit_for.as_deref() != Some(org) {
        page.audit_for = Some(org.to_string());
        acts.push(Act::Audit(org.to_string()));
    }
    let Some(entries) = state.audit.clone() else {
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        return;
    };
    if entries.is_empty() {
        widgets::label(ui, tr("Nothing yet."), t.text_secondary);
        return;
    }
    let groups = state.groups.clone().unwrap_or_default();
    let projects = state.projects.clone().unwrap_or_default();
    for e in entries {
        let by = e["by"].as_str().unwrap_or_default().to_string();
        let r = row(ui, t, 40.0);
        avatar(ui, pos2(r.min.x + 24.0, r.center().y), 12.0, &by, &by);
        cell(ui, r, r.min.x + 32.0, r.max.x - 120.0, |ui| {
            ui.label(RichText::new(sentence(&e, people, &groups, &projects)).font(regular(12.0)).color(t.text));
        });
        cell(ui, r, r.max.x - 120.0, r.max.x, |ui| {
            let at = e["at"].as_u64().unwrap_or_default();
            ui.label(RichText::new(crate::canvas::comments::ago(at)).font(regular(11.0)).color(t.text_secondary)).on_hover_text(date(at));
        });
    }
}

/// The Skills tab: the instructions the organization's agents follow, uploaded as `.skill`
/// packages. Owners and admins upload and remove them; everyone reads them and can bring one's
/// component mappings into the open file. The agent lists them in files opened from the
/// organization.
fn skills_tab(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, org: &str, waiting: bool, acts: &mut Vec<Act>) {
    if page.skills_for.as_deref() != Some(org) {
        page.skills_for = Some(org.to_string());
        page.skills = None;
        page.skill_view = None;
        acts.push(Act::Skills("org.skills", json!({"org": org})));
    }
    let Some(list) = page.skills.clone() else {
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        return;
    };
    if let Some(view) = page.skill_view.clone() {
        skill_view(ui, t, &view);
        ui.add_space(12.0);
        if widgets::button(ui, tr("Back to skills"), false, true).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            page.skill_view = None;
        }
        return;
    }
    let editable = list["editable"].as_bool().unwrap_or(false);
    widgets::label(
        ui,
        tr(
            "Skills are instructions the organization's agents follow, uploaded as a .skill file (a zip with a SKILL.md) or a SKILL.md. In files opened from the organization, the agent lists them; agents connected through MCP read them too.",
        ),
        t.text_secondary,
    );
    ui.add_space(12.0);
    let skills: Vec<Value> = list["skills"].as_array().cloned().unwrap_or_default();
    if skills.is_empty() {
        widgets::label(ui, tr("No skills yet."), t.text_secondary);
    }
    for k in &skills {
        let r = row(ui, t, ROW_H);
        let name = k["name"].as_str().unwrap_or_default().to_string();
        let id = k["skill"].as_str().unwrap_or_default().to_string();
        let mappings = k["mappings"].as_bool().unwrap_or(false);
        cell(ui, r, r.min.x, r.max.x - 380.0, |ui| {
            ui.add(egui::Label::new(RichText::new(&name).font(semibold(13.0)).color(t.text)).truncate());
            let files = k["files"].as_array().map_or(0, Vec::len).to_string();
            let by = k["by"].as_str().unwrap_or_default();
            let line = if mappings {
                trf("{files} files · component mappings · {by}", &[("files", &files), ("by", &by)])
            } else {
                trf("{files} files · {by}", &[("files", &files), ("by", &by)])
            };
            let desc = k["description"].as_str().unwrap_or_default();
            ui.add(egui::Label::new(RichText::new(format!("{desc} · {line}")).font(regular(11.0)).color(t.text_secondary)).truncate())
                .on_hover_text(desc);
        });
        cell(ui, r, r.max.x - 380.0, r.max.x, |ui| {
            if widgets::button(ui, &trf("Read {name}", &[("name", &name)]), false, !waiting).clicked() {
                acts.push(Act::Skills("org.skill", json!({"org": org, "skill": id})));
            }
            if mappings && widgets::button(ui, &trf("Use {name} in the open file", &[("name", &name)]), false, !waiting).clicked() {
                acts.push(Act::Skills("org.useSkill", json!({"org": org, "skill": id})));
            }
            if editable && widgets::button(ui, &trf("Delete {name}", &[("name", &name)]), false, !waiting).clicked() {
                acts.push(Act::Skills("org.deleteSkill", json!({"org": org, "skill": id})));
            }
        });
    }
    if editable {
        ui.add_space(12.0);
        let room = skills.len() < figcraft_engine::org_skills::MAX_ORG_SKILLS;
        if widgets::button(ui, tr("Upload .skill…"), true, !waiting && room).clicked() {
            acts.push(Act::UploadSkill(org.to_string()));
        }
        ui.add_space(4.0);
        widgets::label(ui, tr("A skill with the same name is replaced."), t.text_secondary);
    } else {
        ui.add_space(8.0);
        widgets::label(ui, tr("Only the organization's owners and admins change them."), t.text_secondary);
    }
}

/// One skill as `org.skill` answered it: its instructions and the files it carries.
fn skill_view(ui: &mut Ui, t: &Tokens, v: &Value) {
    let name = v["name"].as_str().unwrap_or_default();
    ui.label(RichText::new(name).font(semibold(15.0)).color(t.text));
    widgets::label(ui, v["description"].as_str().unwrap_or_default(), t.text_secondary);
    ui.add_space(10.0);
    let mut text = v["instructions"].as_str().unwrap_or_default().to_string();
    egui::ScrollArea::vertical().max_height(360.0).id_salt("skill_instructions").show(ui, |ui| {
        let resp = ui.add(egui::TextEdit::multiline(&mut text).interactive(false).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
        a11y::text(&resp, tr("Instructions"), &text);
    });
    let files: Vec<String> = v["files"].as_array().into_iter().flatten().filter_map(|f| f["path"].as_str().map(str::to_string)).collect();
    if !files.is_empty() {
        ui.add_space(8.0);
        widgets::label(ui, &trf("Files it carries: {files}", &[("files", &files.join(", "))]), t.text_secondary);
    }
    let skipped: Vec<String> = v["skipped"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect();
    if !skipped.is_empty() {
        widgets::label(ui, &trf("Left out (not text): {files}", &[("files", &skipped.join(", "))]), t.text_secondary);
    }
}

/// What `org.applyDesignSystem` did, for a toast.
fn applied_note(v: &Value) -> String {
    let added = v["library"]["added"].as_bool().unwrap_or(false);
    let review = v["review"].as_bool().unwrap_or(false);
    let name = v["library"]["name"].as_str().unwrap_or_default();
    match (added, review) {
        (true, true) => trf("Turned on {name} and the review rules in this file", &[("name", &name)]),
        (true, false) => trf("Turned on {name} in this file", &[("name", &name)]),
        (false, true) => tr("Applied the review rules to this file").to_string(),
        (false, false) => tr("This file follows the design system already").to_string(),
    }
}

/// The review presets, as `design.configure` names them, and their labels.
const PRESETS: [(&str, &str); 3] =
    [("recommended", tr_noop("Recommended")), ("strict", tr_noop("Strict")), ("accessibility", tr_noop("Accessibility"))];

/// The Design system tab: the official library and the review rules the organization's files
/// follow. Owners and admins change them; files opened from the organization's projects turn the
/// library on and take the rules when they have none of their own.
fn design_tab(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, projects: &[Value], org: &str, waiting: bool, acts: &mut Vec<Act>) {
    if page.design_for.as_deref() != Some(org) {
        page.design_for = Some(org.to_string());
        page.design = None;
        acts.push(Act::Design("org.designSystem", json!({"org": org})));
    }
    let Some(design) = page.design.clone() else {
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        return;
    };
    let editable = design["editable"].as_bool().unwrap_or(false);
    widgets::label(
        ui,
        tr("Files opened from the organization's projects turn this library on, and take these review rules when they have none of their own."),
        t.text_secondary,
    );
    ui.add_space(16.0);

    // The official library.
    ui.label(RichText::new(tr("Official library")).font(semibold(12.0)).color(t.text));
    ui.add_space(6.0);
    let choices: Vec<(String, String)> = design["choices"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| (c["file"].as_str().unwrap_or_default().to_string(), c["name"].as_str().unwrap_or_default().to_string()))
        .collect();
    let current_name = design["library"]["name"].as_str().unwrap_or_default().to_string();
    let shown = match &page.design_form.library {
        None => tr("None").to_string(),
        Some(f) => choices.iter().find(|(id, _)| id == f).map_or_else(|| current_name.clone(), |(_, n)| n.clone()),
    };
    if editable {
        ui.horizontal(|ui| {
            let resp = widgets::dropdown(ui, &shown, 240.0, None);
            a11y::combo(&resp, tr("Official library"), &shown, a11y::menu_open(&resp));
            crate::right::menu_popup(&resp).show(|ui| {
                if crate::right::menu_item(ui, tr("None"), "") {
                    page.design_form.library = None;
                    ui.close();
                }
                for (id, name) in &choices {
                    if crate::right::menu_item(ui, name, "") {
                        page.design_form.library = Some(id.clone());
                        ui.close();
                    }
                }
            });
        });
        if choices.is_empty() {
            ui.add_space(4.0);
            widgets::label(
                ui,
                tr("Publish a file's library to the server and move the file into one of the projects to offer it here."),
                t.text_secondary,
            );
        }
        ui.add_space(8.0);
        design_upload(ui, t, page, projects, org, waiting, acts);
    } else {
        widgets::label(ui, &shown, t.text);
    }
    ui.add_space(20.0);

    // Where it is documented, and what the rules can't say.
    ui.label(RichText::new(tr("Documentation and guidelines")).font(semibold(12.0)).color(t.text));
    ui.add_space(6.0);
    if editable {
        let fields: [(&str, &str, &str, &mut String); 2] = [
            ("org_design_docs_url", tr_noop("Documentation (https:// address)"), "https://…", &mut page.design_form.docs_url),
            ("org_design_docs_label", tr_noop("Its name"), "", &mut page.design_form.docs_label),
        ];
        for (id, label, hint, text) in fields {
            ui.horizontal(|ui| {
                ui.add_sized([240.0, 24.0], egui::Label::new(RichText::new(tr(label)).font(regular(12.0)).color(t.text_secondary)));
                let resp = widgets::text_input(ui, Id::unique(id), text, 280.0, hint);
                a11y::text(&resp, tr(label), text);
            });
            ui.add_space(6.0);
        }
        ui.label(
            RichText::new(tr("Guidelines agents follow (Markdown): tone, layout principles, what the rules can't say"))
                .font(regular(12.0))
                .color(t.text_secondary),
        );
        ui.add_space(4.0);
        let resp = ui.add(
            egui::TextEdit::multiline(&mut page.design_form.guidelines)
                .id(Id::unique("org_design_guidelines"))
                .desired_rows(5)
                .desired_width(f32::INFINITY)
                .char_limit(figcraft_engine::org_design::MAX_ORG_GUIDELINES),
        );
        a11y::text(&resp, tr("Guidelines"), &page.design_form.guidelines);
    } else {
        let url = page.design_form.docs_url.clone();
        if url.is_empty() {
            widgets::label(ui, tr("No documentation linked."), t.text_secondary);
        } else {
            let label = if page.design_form.docs_label.is_empty() { url.clone() } else { page.design_form.docs_label.clone() };
            ui.hyperlink_to(label, url);
        }
        if !page.design_form.guidelines.is_empty() {
            ui.add_space(4.0);
            widgets::label(ui, &page.design_form.guidelines, t.text);
        }
    }
    ui.add_space(20.0);

    // The review rules.
    ui.label(RichText::new(tr("Review rules")).font(semibold(12.0)).color(t.text));
    ui.add_space(6.0);
    let preset_label =
        PRESETS.iter().find(|(id, _)| *id == page.design_form.preset).map_or_else(|| page.design_form.preset.clone(), |(_, l)| tr(l).to_string());
    if editable {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Strictness")).font(regular(12.0)).color(t.text_secondary));
            let resp = widgets::dropdown(ui, &preset_label, 160.0, None);
            a11y::combo(&resp, tr("Strictness"), &preset_label, a11y::menu_open(&resp));
            crate::right::menu_popup(&resp).show(|ui| {
                for (id, label) in PRESETS {
                    if crate::right::menu_item(ui, tr(label), "") {
                        page.design_form.preset = id.to_string();
                        ui.close();
                    }
                }
            });
        });
        ui.add_space(8.0);
        let fields: [(&str, &str, &mut String); 3] = [
            ("org_design_grid", tr_noop("Spacing grid (px)"), &mut page.design_form.grid),
            ("org_design_radii", tr_noop("Corner radii (px, comma-separated)"), &mut page.design_form.radii),
            ("org_design_brand", tr_noop("Brand colours (#RRGGBB, comma-separated)"), &mut page.design_form.brand),
        ];
        for (id, label, text) in fields {
            ui.horizontal(|ui| {
                ui.add_sized([240.0, 24.0], egui::Label::new(RichText::new(tr(label)).font(regular(12.0)).color(t.text_secondary)));
                let resp = widgets::text_input(ui, Id::unique(id), text, 280.0, "");
                a11y::text(&resp, tr(label), text);
            });
            ui.add_space(6.0);
        }
    } else {
        let summary = trf(
            "{preset} · grid {grid} px · radii {radii} · brand {brand}",
            &[
                ("preset", &preset_label),
                ("grid", &page.design_form.grid),
                ("radii", &if page.design_form.radii.is_empty() { "—".to_string() } else { page.design_form.radii.clone() }),
                ("brand", &if page.design_form.brand.is_empty() { "—".to_string() } else { page.design_form.brand.clone() }),
            ],
        );
        widgets::label(ui, &summary, t.text);
        ui.add_space(6.0);
        widgets::label(ui, tr("Only the organization's owners and admins change it."), t.text_secondary);
    }
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        if editable {
            let review = page.design_form.review(&design);
            let changed = page.design_form != DesignForm::from(&design);
            if widgets::button(ui, tr("Save"), true, changed && review.is_ok() && !waiting).clicked()
                && let Ok(review) = &review
            {
                let f = &page.design_form;
                acts.push(Act::Design(
                    "org.setDesignSystem",
                    json!({"org": org, "library": f.library, "review": review, "docsUrl": f.docs_url, "docsLabel": f.docs_label, "guidelines": f.guidelines}),
                ));
            }
            if let Err(why) = review {
                widgets::label(ui, &why, t.danger);
            }
        }
        if widgets::button(ui, tr("Apply to the open file"), false, !waiting).clicked() {
            acts.push(Act::Design("org.applyDesignSystem", json!({"org": org})));
        }
    });
}

/// Upload a Kligma file as the design system: the project it goes into, then the file.
fn design_upload(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, projects: &[Value], org: &str, waiting: bool, acts: &mut Vec<Act>) {
    let named: Vec<(String, String)> =
        projects.iter().filter_map(|p| Some((p["project"].as_str()?.to_string(), p["name"].as_str().unwrap_or_default().to_string()))).collect();
    if named.is_empty() {
        widgets::label(ui, tr("Make a project first to upload a Kligma file as the design system."), t.text_secondary);
        return;
    }
    if page.design_project.as_ref().is_none_or(|p| !named.iter().any(|(id, _)| id == p)) {
        page.design_project = named.first().map(|(id, _)| id.clone());
    }
    let project = page.design_project.clone().unwrap_or_default();
    let shown = named.iter().find(|(id, _)| *id == project).map(|(_, n)| n.clone()).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Or upload a Kligma file into")).font(regular(12.0)).color(t.text_secondary));
        let resp = widgets::dropdown(ui, &shown, 180.0, None);
        a11y::combo(&resp, tr("Project for the design system file"), &shown, a11y::menu_open(&resp));
        crate::right::menu_popup(&resp).show(|ui| {
            for (id, name) in &named {
                if crate::right::menu_item(ui, name, "") {
                    page.design_project = Some(id.clone());
                    ui.close();
                }
            }
        });
        if widgets::button(ui, tr("Upload Kligma file…"), false, !waiting).clicked() {
            acts.push(Act::UploadDesign(org.to_string(), project.clone()));
        }
    });
    ui.add_space(4.0);
    widgets::label(ui, tr("Its components, styles and variables are published as its library, and it becomes the official one."), t.text_secondary);
}

#[allow(clippy::too_many_arguments)]
fn settings_tab(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, org: &str, detail: Option<&Value>, mine: Role, waiting: bool, acts: &mut Vec<Act>) {
    let name = detail.and_then(|d| d["name"].as_str()).unwrap_or_default().to_string();
    if manages(mine) {
        ui.label(RichText::new(tr("Name")).font(semibold(12.0)).color(t.text));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let text = page.rename.get_or_insert_with(|| name.clone());
            let resp = widgets::text_input(ui, Id::unique("org_rename"), text, 280.0, tr("Organization name"));
            a11y::text(&resp, tr("Organization name"), text);
            let new = text.trim().to_string();
            if widgets::button(ui, tr("Save"), false, !new.is_empty() && new != name && !waiting).clicked() {
                acts.push(Act::Org("org.rename", json!({"org": org, "name": new})));
                page.rename = None;
            }
        });
        ui.add_space(28.0);
    }
    // Leaving and deleting, apart from everything else.
    egui::Frame::NONE.stroke(Stroke::new(1.0, t.danger)).corner_radius(CornerRadius::same(8)).inner_margin(16).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(tr("Leave or delete")).font(semibold(12.0)).color(t.danger));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if widgets::button(ui, tr("Leave organization"), false, !waiting).clicked() {
                acts.push(Act::Org("org.leave", json!({"org": org})));
            }
            widgets::label(ui, tr("You lose access to its projects and to what is shared with it."), t.text_secondary);
        });
        if mine == Role::Owner {
            ui.add_space(10.0);
            if page.confirm_delete {
                widgets::label(ui, &trf("Delete {name}, its projects and groups? This can't be undone.", &[("name", &name)]), t.danger);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if widgets::button(ui, tr("Delete organization"), true, !waiting).clicked() {
                        acts.push(Act::Org("org.delete", json!({"org": org})));
                        page.confirm_delete = false;
                    }
                    if widgets::button(ui, tr("Cancel"), false, true).clicked() {
                        page.confirm_delete = false;
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    if widgets::button(ui, tr("Delete organization…"), false, !waiting).clicked() {
                        page.confirm_delete = true;
                    }
                    widgets::label(ui, tr("Only owners can delete it."), t.text_secondary);
                });
            }
        }
    });
}
