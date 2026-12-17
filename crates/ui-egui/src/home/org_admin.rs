//! Home ▸ Organization and Home ▸ Projects: the one place for the organizations on the server for
//! online sharing (Preferences ▸ Server for online sharing). Projects are the only folders Kligma
//! has, so they are always in the sidebar, which also lists them ([`sidebar_projects`]); signed out,
//! the page asks to sign in. Organization shows once signed in. Account ▸ Organizations… and
//! Preferences come here too ([`go_to`]).
//!
//! The Organization page is laid out as administration consoles usually are: a header with the
//! organization (a switcher between yours, each with your role in it), your role, how many people
//! are in it and the one primary action (Invite people, for owners and admins), then tabs. People
//! is a table (person, role, status, when added, a row menu) with a search and a role filter;
//! Groups, Design system, Skills and Activity follow, and Settings keeps renaming apart from a
//! danger zone (leaving, and deleting after typing the organization's name). Members and guests
//! see the same page to read: no invitations, no role menus. Inviting is a window: several
//! addresses at once, a role with what it allows, and what became of each address.
//!
//! Who makes organizations is the server's to say (`org.policy`): where its administrators make
//! them in its admin dashboard, the page says so, and gives them the dashboard; elsewhere New
//! organization… makes one here. Everything runs the `org.*`, `project.*`, `group.*` and
//! `sharing.*` commands on the state in [`crate::dialogs::orgs_ui`]. Text is in egui labels, so it
//! is in the accessibility tree; tabs are tab nodes and every control is named.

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

    /// Whether Organization and Projects are in the sidebar: signed in to the server for online
    /// sharing (or in an organization, as the server last said).
    pub fn shows(&self) -> bool {
        self.asked.is_some() || self.manages || self.member
    }
}

/// Go to Home ▸ Organization (from Account ▸ Organizations… or Preferences): the home screen, the
/// section, and the organizations asked for again.
pub(crate) fn go_to(app: &mut FigApp, ctx: &egui::Context) {
    app.ui.preferences = false;
    app.ui.home = true;
    app.ui.home_view.file_query.clear();
    app.ui.home_view.section = Section::Organization;
    if let Some((server, _)) = account(app) {
        crate::dialogs::orgs_start(app, ctx, &server);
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
pub(crate) fn account(app: &FigApp) -> Option<(String, String)> {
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
        // Projects stays, asking to sign in again.
        if app.ui.home_view.section == Section::Organization {
            app.ui.home_view.section = Section::Recents;
        }
        app.ui.home_view.org_page.folder = None;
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

/// The files' pictures on their cards, by file id: the picture's hash and its texture.
#[derive(Default)]
pub(crate) struct Thumbs(std::collections::HashMap<String, (String, egui::TextureHandle)>);

impl std::fmt::Debug for Thumbs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Thumbs").field("files", &self.0.len()).finish()
    }
}

impl std::ops::Deref for Thumbs {
    type Target = std::collections::HashMap<String, (String, egui::TextureHandle)>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Thumbs {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// What the page keeps between frames (the organization's data is in [`orgs_ui::OrgsUi`]).
#[derive(Debug, Default)]
pub struct OrgPage {
    pub tab: OrgTab,
    /// The People search and role filter.
    pub query: String,
    pub role: Option<Role>,
    /// The Invite people window, while open.
    pub invite: Option<InviteForm>,
    /// The New organization window, while open: the name typed, and whether its field takes focus.
    pub new_org: Option<(String, bool)>,
    /// Someone about to be removed (their email address and name), waiting for a yes.
    pub removing: Option<(String, String)>,
    /// The organization whose activity was asked for.
    audit_for: Option<String>,
    /// A new name being typed in Settings; a delete waiting for its confirmation, and the name
    /// typed to confirm it.
    pub rename: Option<String>,
    pub confirm_delete: bool,
    pub delete_typed: String,
    focus_delete: bool,
    /// Projects: the folder open (a project id), how folders are ordered and shown, and each
    /// folder's files as the server last listed them (for its tiles and last change), with the
    /// organization they were asked for.
    pub folder: Option<String>,
    pub sort: FolderSort,
    pub as_list: bool,
    pub(crate) previews: std::collections::BTreeMap<String, Vec<Value>>,
    /// Each folder's file count when its files were asked for: a new count asks again.
    pub(crate) previewed: std::collections::BTreeMap<String, u64>,
    /// The files' pictures shown on their cards (`project.thumbnails`), by file id: the picture's
    /// hash and its texture.
    pub(crate) thumbs: Thumbs,
    /// A folder's files are on their way (one request at a time: a second would replace it).
    loading: bool,
    previews_org: String,
    /// The name typed for a new file in the open folder.
    pub new_file: String,
    /// When the projects and the open folder's files were last asked for again (the frame's time),
    /// so changes others make (new files, renames, moves) show while the page is open.
    refreshed: f64,
    /// Design system: the organization asked about, its answer (`org.designSystem`) and the form.
    design_for: Option<String>,
    pub(crate) design: Option<Value>,
    pub(crate) design_form: DesignForm,
    /// The Library window (open when `Some`).
    pub(crate) library_window: Option<LibraryWindow>,
    /// The organization and name of the file open now, when it was opened from an organization's
    /// project (the design system can be applied to it).
    pub(crate) open_file: Option<(String, String)>,
    /// Skills: the organization asked about, its answer (`org.skills`) and the skill being read
    /// (`org.skill`).
    skills_for: Option<String>,
    pub(crate) skills: Option<Value>,
    pub(crate) skill_view: Option<Value>,
    /// The Import from Claude Code window (open when `Some`).
    pub(crate) import: Option<ImportWindow>,
}

/// The Import from Claude Code window: what was found in the folder looked in (`org.scanSkills`),
/// the skills chosen (by their folder's path), and once imported what became of each.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ImportWindow {
    pub found: Option<Value>,
    pub chosen: std::collections::BTreeSet<String>,
    pub results: Option<Vec<Value>>,
    pub importing: bool,
}

impl ImportWindow {
    /// The window showing `found`, every skill that can go chosen.
    pub(crate) fn with(found: Value) -> Self {
        let chosen = found["skills"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|k| k["error"].is_null())
            .filter_map(|k| k["path"].as_str().map(str::to_string))
            .collect();
        ImportWindow { found: Some(found), chosen, ..ImportWindow::default() }
    }
}

/// The Invite people window: the addresses typed (one or several, separated by commas, spaces or
/// new lines), the role they get, whether the field takes focus, and what became of each address
/// sent (`None` while on its way, then `Ok` or why not).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct InviteForm {
    pub emails: String,
    pub role: Role,
    focus: bool,
    pub results: Vec<(String, Option<Result<(), String>>)>,
    /// The organization the addresses are invited to, and the one on its way to the server
    /// (invitations go one at a time: a second request would replace the first's answer).
    org: String,
    sending: Option<String>,
}

impl InviteForm {
    fn new() -> Self {
        InviteForm { focus: true, ..InviteForm::default() }
    }
}

/// The addresses in `text`, one or several (commas, semicolons, spaces or new lines between them),
/// in lower case, each once; and the words that aren't addresses.
pub(crate) fn addresses(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for word in text.split([',', ';', ' ', '\n', '\t']).map(str::trim).filter(|w| !w.is_empty()) {
        let w = word.trim_matches(['<', '>']).to_lowercase();
        let ok = w.split('@').count() == 2 && !w.starts_with('@') && w.rsplit('@').next().is_some_and(|d| d.contains('.') && !d.ends_with('.'));
        let list = if ok { &mut good } else { &mut bad };
        if !list.contains(&w) {
            list.push(w);
        }
    }
    (good, bad)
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
    /// Where its documentation is, its label, and the written guidelines.
    pub docs_url: String,
    pub docs_label: String,
    pub guidelines: String,
}

impl DesignForm {
    /// The form for `design` (an `org.designSystem` answer).
    pub(crate) fn from(design: &Value) -> Self {
        DesignForm {
            library: design["library"]["file"].as_str().map(str::to_string),
            docs_url: design["docs"]["url"].as_str().unwrap_or_default().to_string(),
            docs_label: design["docs"]["label"].as_str().unwrap_or_default().to_string(),
            guidelines: design["guidelines"].as_str().unwrap_or_default().to_string(),
        }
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
    /// Ask for the organizations again (after an invitation, someone may be in one now).
    Reload,
    Project(&'static str, Value),
    Group(&'static str, Value),
    Audit(String),
    /// Ask for a project's files, for its folder's tiles.
    Preview(String),
    /// Show who a file is shared with, in the Share window.
    Share(String),
    /// An `org.*DesignSystem` command; its answer fills the Design system tab (applying says what
    /// it did instead).
    Design(&'static str, Value),
    /// An `org.*Skill*` command; its answer fills the Skills tab (`org.skill` opens one to read,
    /// using one says what it did).
    Skills(&'static str, Value),
    /// Pick a `.skill` file and upload it to the organization.
    UploadSkill(String),
    /// Look for skill folders (`None`: Claude Code's ~/.claude/skills) for the Import window.
    ScanSkills(Option<String>),
    /// Pick a folder to look for skills in.
    PickSkillFolder,
    /// Import the chosen skill folders (org, folder looked in, the chosen folders).
    ImportSkills(String, String, Vec<String>),
    /// Pick a Kligma file and make it the organization's design system, in a project (org, project).
    UploadDesign(String, String),
    /// Open the Move to project window for a file of a project (file, name, the project it is in).
    MoveWindow(String, String, String),
    /// Move a file to another project of the organization shown (file, name, project, its name).
    MoveTo(String, String, String, String),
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
    if account(app).is_none() {
        signed_out_projects(app, ui, t);
        return;
    }
    let now = ui.input(|i| i.time);
    let page_state = &mut app.ui.home_view.org_page;
    if page_state.refreshed == 0.0 {
        page_state.refreshed = now;
    } else if now - page_state.refreshed >= super::org_recents::REFRESH {
        page_state.refreshed = now;
        // The open folder's files (or every folder's tiles) are asked for again too.
        match page_state.folder.clone() {
            Some(open) => {
                page_state.previewed.remove(&open);
            }
            None => page_state.previewed.clear(),
        }
        let ctx = ui.ctx().clone();
        orgs_ui::moved(app, &ctx);
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(super::org_recents::REFRESH));
    page(app, ui, t, tr("Projects"), draw_projects);
}

/// Projects while signed out: what they are, and the way to sign in (or to Preferences, with no
/// server for online sharing set).
fn signed_out_projects(app: &mut FigApp, ui: &mut Ui, t: &Tokens) {
    super::heading(ui, t, tr("Projects"));
    let about =
        tr("Projects are your organization's folders on the server for online sharing: every file in one is online, for everyone in the project.");
    widgets::label(ui, about, t.text_secondary);
    ui.add_space(12.0);
    let server = app.session.prefs.publish_server.trim().to_string();
    if server.is_empty() {
        widgets::label(ui, tr("Choose the server for online sharing in Preferences, then sign in to see your projects."), t.text_secondary);
        ui.add_space(12.0);
        if widgets::button(ui, tr("Open Preferences"), true, true).clicked() {
            app.ui.preferences = true;
        }
        return;
    }
    widgets::label(ui, tr("Sign in to see your organization's projects."), t.text_secondary);
    ui.add_space(12.0);
    let signing_in = app.session.waiting_for("account.signIn") || app.ui.sign_in.is_some();
    if widgets::button(ui, tr("Sign in"), true, !signing_in).clicked() {
        let ctx = ui.ctx().clone();
        crate::dialogs::sign_in::open(app, &ctx, &server);
    }
}

/// Go to a project's folder in Home ▸ Projects.
fn open_project(app: &mut FigApp, project: &str) {
    app.ui.home_view.section = Section::OrgProjects;
    app.ui.home_view.file_query.clear();
    let page = &mut app.ui.home_view.org_page;
    // Its files are asked for again: others may have added some since.
    page.previewed.remove(project);
    page.folder = Some(project.to_string());
}

/// The projects you see in the organization shown ((id, name), by name), once the server said.
fn visible_projects(app: &FigApp) -> Vec<(String, String)> {
    let Some(o) = app.ui.orgs.as_ref() else { return Vec::new() };
    let mut out: Vec<(String, String)> = o
        .projects
        .iter()
        .flatten()
        .filter(|p| p["yours"].as_str() != Some("none"))
        .filter_map(|p| Some((p["project"].as_str()?.to_string(), p["name"].as_str().unwrap_or_default().to_string())))
        .collect();
    out.sort_by_key(|(_, name)| name.to_lowercase());
    out
}

/// The sidebar's list of the organization's projects (below the sections): each opens its folder.
/// Signed in and in an organization only; the organizations are asked for here when Home ›
/// Projects hasn't yet.
pub(crate) fn sidebar_projects(app: &mut FigApp, ui: &mut Ui, t: &Tokens, area: Rect) {
    let Some((server, email)) = account(app) else { return };
    if area.height() < 40.0 || !app.ui.home_view.orgs.member {
        return;
    }
    if app.ui.orgs.as_ref().is_none_or(|o| o.server != server || o.account != email) {
        let ctx = ui.ctx().clone();
        crate::dialogs::orgs_start(app, &ctx, &server);
    }
    let org_name = app.ui.orgs.as_ref().and_then(|o| o.detail.as_ref()).and_then(|d| d["name"].as_str()).unwrap_or_default().to_string();
    let head = Rect::from_min_size(area.min, vec2(area.width(), 24.0));
    let title = if org_name.is_empty() { tr("Projects").to_string() } else { org_name };
    let shown = widgets::elide_font(ui, &title, head.width() - 24.0, semibold(11.0));
    ui.painter().text(pos2(head.min.x + 12.0, head.center().y), egui::Align2::LEFT_CENTER, shown, semibold(11.0), t.text_secondary);
    let projects = visible_projects(app);
    let list = Rect::from_min_max(pos2(area.min.x, head.max.y + 2.0), area.max);
    if projects.is_empty() {
        let say = if app.ui.orgs.as_ref().is_some_and(|o| o.projects.is_some()) { tr("No projects yet") } else { tr("Asking the server…") };
        let galley = ui.painter().layout(say.to_string(), regular(11.0), t.text_tertiary, list.width() - 24.0);
        ui.painter().galley(pos2(list.min.x + 12.0, list.min.y + 6.0), galley, t.text_tertiary);
        return;
    }
    let current = (app.ui.home_view.section == Section::OrgProjects && app.ui.home_view.file_query.trim().is_empty())
        .then(|| app.ui.home_view.org_page.folder.clone())
        .flatten();
    let mut chosen = None;
    ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
        egui::ScrollArea::vertical().id_salt("home_sidebar_projects").auto_shrink([false, false]).show(ui, |ui| {
            for (id, name) in &projects {
                let (r, _) = ui.allocate_exact_size(vec2(list.width(), 30.0), Sense::hover());
                let resp = ui.interact(r, Id::unique(("home_sidebar_project", id)), Sense::click());
                let on = current.as_deref() == Some(id.as_str());
                a11y::tab(&resp, name, on);
                if on || resp.hovered() {
                    ui.painter().rect_filled(r, CornerRadius::same(5), if on { t.selected_row } else { t.hover });
                }
                focus_ring(ui, t, r, &resp, 5);
                icons::paint(ui.painter(), Rect::from_center_size(pos2(r.min.x + 20.0, r.center().y), vec2(16.0, 16.0)), Icon::Folder, t.icon);
                let text = widgets::elide_font(ui, name, r.width() - 48.0, regular(12.0));
                ui.painter().text(pos2(r.min.x + 36.0, r.center().y), egui::Align2::LEFT_CENTER, text, regular(12.0), t.text);
                if resp.clicked() {
                    chosen = Some(id.clone());
                }
            }
        });
    });
    if let Some(id) = chosen {
        open_project(app, &id);
    }
}

/// The home search over the organization shown: its projects by name, and the files of the
/// projects whose files were listed. How many matched.
pub(crate) fn search(app: &mut FigApp, ui: &mut Ui, t: &Tokens, query: &str) -> usize {
    if account(app).is_none() {
        return 0;
    }
    let projects = visible_projects(app);
    let names: std::collections::BTreeMap<&str, &str> = projects.iter().map(|(id, name)| (id.as_str(), name.as_str())).collect();
    let found: Vec<&(String, String)> = projects.iter().filter(|(_, name)| name.to_lowercase().contains(query)).collect();
    let page = &app.ui.home_view.org_page;
    let files: Vec<(String, String, String)> = page
        .previews
        .iter()
        .filter(|(project, _)| names.contains_key(project.as_str()))
        .flat_map(|(project, files)| {
            files.iter().filter_map(move |f| {
                let name = f["name"].as_str().unwrap_or_default();
                name.to_lowercase().contains(query).then(|| (f["file"].as_str().unwrap_or_default().to_string(), name.to_string(), project.clone()))
            })
        })
        .collect();
    if found.is_empty() && files.is_empty() {
        return 0;
    }
    super::subheading(ui, t, tr("Projects"));
    let org = app.ui.orgs.as_ref().and_then(|o| o.selected.clone()).unwrap_or_default();
    let mut go_to = None;
    for (id, name) in &found {
        let row = super::FileRow {
            mark: Some((Icon::Folder, t.icon_secondary)),
            name,
            ink: t.text,
            detail: tr("Project"),
            detail_size: 11.0,
            detail_ink: t.text_secondary,
        };
        if super::listed(ui, t, ui.scope_id().with(("search_project", id)), 36.0, &row) {
            go_to = Some(id.clone());
        }
    }
    let mut open = None;
    for (file, name, project) in &files {
        let row = super::FileRow {
            mark: Some((Icon::Page, t.icon_secondary)),
            name,
            ink: t.text,
            detail: names.get(project.as_str()).copied().unwrap_or_default(),
            detail_size: 11.0,
            detail_ink: t.text_secondary,
        };
        if super::listed(ui, t, ui.scope_id().with(("search_project_file", file)), 36.0, &row) {
            open = Some(json!({"file": file, "org": org, "project": project, "name": name}));
        }
    }
    let count = found.len() + files.len();
    if let Some(id) = go_to {
        open_project(app, &id);
    }
    if let Some(params) = open {
        let ctx = ui.ctx().clone();
        orgs_ui::project_change(app, &ctx, "project.open", params);
    }
    count
}

/// A page on the organizations of the server for online sharing: asks for them first, draws with
/// `draw`, then does what was clicked.
fn page(app: &mut FigApp, ui: &mut Ui, t: &Tokens, title: &str, draw: Draw) {
    let Some((server, email)) = account(app) else {
        super::heading(ui, t, title);
        widgets::label(ui, tr("Sign in to the server for online sharing in Preferences to manage your organization."), t.text_secondary);
        return;
    };
    let ctx = ui.ctx().clone();
    if app.ui.orgs.as_ref().is_none_or(|o| o.server != server || o.account != email) {
        crate::dialogs::orgs_start(app, &ctx, &server);
    }
    let (waiting, me) = orgs_ui::context(app);
    app.ui.home_view.org_page.loading = app.session.waiting_for("project.files");
    let open_name = app.session.ds().map(|d| d.doc.name.clone()).unwrap_or_default();
    app.ui.home_view.org_page.open_file = app.session.doc_org().map(|(_, org)| (org, open_name));
    let importing = app.session.waiting_for("org.importSkills");
    if let Some(w) = app.ui.home_view.org_page.import.as_mut() {
        w.importing = importing;
    }
    let mut acts = Vec::new();
    {
        let u = &mut app.ui;
        let (Some(state), page) = (u.orgs.as_mut(), &mut u.home_view.org_page) else { return };
        let width = ui.available_width().min(MAX_W);
        ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            draw(ui, t, state, page, waiting, &me, &mut acts);
        });
        windows(&ctx, t, state, page, waiting, &mut acts);
    }
    apply(app, &ctx, &server, acts);
    send_invitations(app, &ctx, &server);
}

/// Whether one of the page's windows is open (Escape closes it: [`crate::dialogs::keys`]).
pub(crate) fn window_open(u: &crate::UiState) -> bool {
    let page = &u.home_view.org_page;
    u.orgs.as_ref().is_some_and(|o| o.share.is_some())
        || page.invite.is_some()
        || page.new_org.is_some()
        || page.removing.is_some()
        || page.library_window.is_some()
        || page.import.is_some()
}

/// Close the topmost of the page's windows; false when none is open.
pub(crate) fn close_window(u: &mut crate::UiState) -> bool {
    if let Some(o) = u.orgs.as_mut()
        && o.share.take().is_some()
    {
        return true;
    }
    let page = &mut u.home_view.org_page;
    page.removing.take().is_some()
        || page.library_window.take().is_some()
        || page.import.take().is_some()
        || page.new_org.take().is_some()
        || page.invite.take().is_some()
}

/// Send the Invite window's next address once the last one's answer is in, and note what became
/// of the last one (its error, when the server said no).
fn send_invitations(app: &mut FigApp, ctx: &egui::Context, server: &str) {
    if app.session.waiting_for("org.invite") {
        return;
    }
    let last_error = app.ui.last_error.clone();
    let Some(form) = app.ui.home_view.org_page.invite.as_mut() else { return };
    if let Some(email) = form.sending.take()
        && let Some(slot) = form.results.iter_mut().find(|(e, r)| *e == email && r.is_none())
    {
        slot.1 = Some(Err(last_error.unwrap_or_else(|| tr("The server didn't take it: try again.").to_string())));
    }
    let Some(next) = form.results.iter().find(|(_, r)| r.is_none()).map(|(e, _)| e.clone()) else { return };
    form.sending = Some(next.clone());
    let params = json!({"server": server, "org": form.org, "email": next, "role": form.role.id()});
    app.ui.last_error = None;
    app.run_background(
        ctx,
        "org.invite",
        params,
        Box::new(move |app, ctx, v| {
            orgs_ui::shown(app, ctx, v);
            if let Some(f) = app.ui.home_view.org_page.invite.as_mut() {
                if let Some(slot) = f.results.iter_mut().find(|(e, _)| *e == next) {
                    slot.1 = Some(Ok(()));
                }
                if f.sending.as_deref() == Some(next.as_str()) {
                    f.sending = None;
                }
            }
            app.toast(trf("Invitation sent to {email}", &[("email", &next)]));
        }),
    );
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
            Act::Reload => orgs_ui::reload(app, ctx, None),
            Act::Share(file) => orgs_ui::load_share(app, ctx, &file),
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
                                // Changes not saved yet stay; only the library is the new one.
                                let untouched = page.design.as_ref().is_none_or(|old| page.design_form == DesignForm::from(old));
                                let fresh = DesignForm::from(d);
                                if untouched {
                                    page.design_form = fresh;
                                } else {
                                    page.design_form.library = fresh.library;
                                }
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
            Act::MoveWindow(file, name, from) => crate::dialogs::move_to_project::open_for_file(app, file, name, from),
            Act::MoveTo(file, name, project, to) => crate::dialogs::move_to_project::move_file(app, ctx, &file, &name, &project, &to),
            Act::ScanSkills(path) => scan_skills(app, path),
            Act::PickSkillFolder => {
                app.pick_folder(tr("Choose a folder with skills"), move |app, path| scan_skills(app, Some(path.to_string_lossy().into_owned())));
            }
            Act::ImportSkills(org, path, chosen) => {
                let params = json!({"org": org, "server": server, "path": path, "skills": chosen});
                app.run_background(
                    ctx,
                    "org.importSkills",
                    params,
                    Box::new(move |app, _, v| {
                        let page = &mut app.ui.home_view.org_page;
                        if let Some(w) = page.import.as_mut() {
                            w.results = Some(v["results"].as_array().cloned().unwrap_or_default());
                        }
                        if page.skills_for.as_deref() == v["org"].as_str() {
                            page.skills = Some(v);
                        }
                    }),
                );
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
                    Box::new(move |app, ctx, v| {
                        let files = v["files"].as_array().cloned().unwrap_or_default();
                        app.ui.home_view.org_page.previews.insert(pid, files);
                        ask_thumbnails(app, ctx);
                    }),
                );
            }
        }
    }
}

/// Ask for the pictures of the files the folders list (`project.thumbnails`: only the changed
/// ones come back), quietly (a server older than files' pictures has none), and make the cards'
/// textures of those that arrived.
fn ask_thumbnails(app: &mut FigApp, ctx: &egui::Context) {
    let Some(server) = app.ui.orgs.as_ref().map(|o| o.server.clone()) else { return };
    let files: Vec<String> =
        app.ui.home_view.org_page.previews.values().flatten().filter_map(|f| f["file"].as_str().map(str::to_string)).take(500).collect();
    if files.is_empty() {
        return;
    }
    app.run_background_quiet(
        ctx,
        "project.thumbnails",
        json!({"server": server, "files": files}),
        Box::new(move |app, ctx, v| {
            let server = v["server"].as_str().unwrap_or_default().to_string();
            for f in v["files"].as_array().into_iter().flatten() {
                let (Some(file), Some(hash)) = (f["file"].as_str(), f["hash"].as_str()) else { continue };
                let thumbs = &mut app.ui.home_view.org_page.thumbs;
                if hash.is_empty() {
                    thumbs.remove(file);
                    continue;
                }
                if thumbs.get(file).is_some_and(|(h, _)| h == hash) {
                    continue;
                }
                let Some((_, png)) = app.session.org_thumbnail(&server, file) else { continue };
                let Some(pic) = figcraft_format::thumbnail::decode_thumbnail(&png, 512) else { continue };
                let image = egui::ColorImage::from_rgba_unmultiplied([pic.width as usize, pic.height as usize], &pic.rgba);
                let texture = ctx.load_texture(format!("org-file:{file}"), image, egui::TextureOptions::LINEAR);
                app.ui.home_view.org_page.thumbs.insert(file.to_string(), (hash.to_string(), texture));
            }
        }),
    );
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

/// A small switcher between the organizations listed (Projects), when there are several.
fn small_switcher(ui: &mut Ui, listed: &[&Value], shown: &str, acts: &mut Vec<Act>) {
    if listed.len() < 2 {
        return;
    }
    let resp = widgets::dropdown(ui, shown, 200.0, None);
    a11y::combo(&resp, &trf("Organization: {name}", &[("name", &shown)]), shown, a11y::menu_open(&resp));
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
        let say = if state.orgs.as_ref().is_some_and(Vec::is_empty) {
            tr("You aren't in an organization yet. Its projects show here once you are.")
        } else {
            tr("Asking the server…")
        };
        widgets::label(ui, say, t.text_secondary);
        outside_projects(ui, t, state, waiting, acts);
        return;
    };
    let mine = role_of(&d);
    let name = d["name"].as_str().unwrap_or_default().to_string();
    let org = d["org"].as_str().unwrap_or_default().to_string();
    ui.horizontal(|ui| {
        mark(ui, &org, &name, 36.0);
        ui.add_space(6.0);
        ui.label(RichText::new(&name).font(semibold(20.0)).color(t.text));
        ui.add_space(6.0);
        tag(ui, t, &role_label(mine));
        ui.add_space(6.0);
        small_switcher(ui, &listed, &name, acts);
    });
    ui.add_space(20.0);
    let in_folder = page.folder.is_some();
    projects_tab(ui, t, state, page, &org, mine, waiting, acts);
    if !in_folder {
        outside_projects(ui, t, state, waiting, acts);
    }
}

/// Below the folders: your files on the server (to share, or to put in one of the projects) and
/// the files others shared with you (to open).
fn outside_projects(ui: &mut Ui, t: &Tokens, state: &orgs_ui::OrgsUi, waiting: bool, acts: &mut Vec<Act>) {
    let projects: Vec<(String, String)> = state
        .projects
        .iter()
        .flatten()
        .filter(|p| p["yours"].as_str().is_some_and(|a| a == "edit"))
        .filter_map(|p| Some((p["project"].as_str()?.to_string(), p["name"].as_str().unwrap_or_default().to_string())))
        .collect();
    let org = state.selected.clone();
    ui.add_space(28.0);
    ui.label(RichText::new(tr("Your files on the server")).font(semibold(14.0)).color(t.text));
    ui.add_space(8.0);
    match &state.my_files {
        None => widgets::label(ui, tr("Asking the server…"), t.text_secondary),
        Some(files) if files.is_empty() => {
            widgets::label(ui, tr("None yet. Files you publish while signed in, or make in a project, show here."), t.text_secondary)
        }
        Some(files) => {
            for f in files {
                let file = f["file"].as_str().unwrap_or_default().to_string();
                let name = f["name"].as_str().unwrap_or_default().to_string();
                let r = row(ui, t, 40.0);
                cell(ui, r, r.min.x, r.max.x - 300.0, |ui| {
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(ui.cursor().min + vec2(8.0, 10.0), vec2(16.0, 16.0)),
                        Icon::Page,
                        t.icon_secondary,
                    );
                    ui.add_space(22.0);
                    ui.add(egui::Label::new(RichText::new(&name).font(regular(12.0)).color(t.text)).truncate());
                });
                cell(ui, r, r.max.x - 300.0, r.max.x, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, &trf("Share {name}…", &[("name", &name)]), false, !waiting).clicked() {
                            acts.push(Act::Share(file.clone()));
                        }
                        if let Some(org) = &org
                            && !projects.is_empty()
                        {
                            let resp = widgets::dropdown(ui, tr("Add to project"), 140.0, None);
                            a11y::combo(&resp, &trf("Add {name} to a project", &[("name", &name)]), "", a11y::menu_open(&resp));
                            crate::right::menu_popup(&resp).show(|ui| {
                                for (pid, pname) in &projects {
                                    if crate::right::menu_item(ui, pname, "") {
                                        if !waiting {
                                            acts.push(Act::Project("project.moveFile", json!({"file": file, "org": org, "project": pid})));
                                        }
                                        ui.close();
                                    }
                                }
                            });
                        }
                    });
                });
            }
        }
    }
    ui.add_space(24.0);
    ui.label(RichText::new(tr("Shared with you")).font(semibold(14.0)).color(t.text));
    ui.add_space(8.0);
    match &state.shared_with_me {
        None => widgets::label(ui, tr("Asking the server…"), t.text_secondary),
        Some(files) if files.is_empty() => {
            widgets::label(ui, tr("Nothing yet. Files people share with your email address show here."), t.text_secondary)
        }
        Some(files) => {
            for f in files {
                let file = f["file"].as_str().unwrap_or_default().to_string();
                let name = f["name"].as_str().unwrap_or_default().to_string();
                let r = row(ui, t, 40.0);
                cell(ui, r, r.min.x, r.max.x - 160.0, |ui| {
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(ui.cursor().min + vec2(8.0, 10.0), vec2(16.0, 16.0)),
                        Icon::Page,
                        t.icon_secondary,
                    );
                    ui.add_space(22.0);
                    ui.add(egui::Label::new(RichText::new(&name).font(regular(12.0)).color(t.text)).truncate());
                    if let Some(a) = f["access"].as_str() {
                        ui.label(RichText::new(access_label(a)).font(regular(11.0)).color(t.text_secondary));
                    }
                });
                cell(ui, r, r.max.x - 160.0, r.max.x, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, &trf("Open {name}", &[("name", &name)]), false, !waiting).clicked() {
                            acts.push(Act::Project("sharing.open", json!({"file": file})));
                        }
                    });
                });
            }
        }
    }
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
    let listed = listed(state, &orgs, |_| true, acts);
    let detail = state.detail.clone().filter(|d| d["org"].as_str() == state.selected.as_deref());
    let Some(d) = detail else {
        super::heading(ui, t, tr("Organization"));
        match &state.orgs {
            Some(list) if list.is_empty() => empty_state(ui, t, state, page, acts),
            _ => widgets::label(ui, tr("Asking the server…"), t.text_secondary),
        }
        return;
    };
    let mine = role_of(&d);
    let org = d["org"].as_str().unwrap_or_default().to_string();
    let name = d["name"].as_str().unwrap_or_default().to_string();
    let people: Vec<Value> = d["people"].as_array().cloned().unwrap_or_default();

    // Header: the organization (a switcher between yours), your role and how many people are in
    // it on the left; the primary action on the right.
    ui.horizontal(|ui| {
        mark(ui, &org, &name, 36.0);
        ui.add_space(4.0);
        org_switcher(ui, t, state, &listed, &name, page, acts);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if manages(mine) && widgets::button(ui, tr("Invite people"), true, !waiting).clicked() {
                page.invite = Some(InviteForm { role: Role::Member, ..InviteForm::new() });
            }
        });
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(44.0);
        tag(ui, t, &role_label(mine));
        ui.label(RichText::new(crate::i18n::trn("{n} people", people.len(), &[])).font(regular(12.0)).color(t.text_secondary));
        if !manages(mine) {
            ui.label(RichText::new("·").font(regular(12.0)).color(t.text_tertiary));
            ui.label(RichText::new(tr("Only its owners and admins change it.")).font(regular(12.0)).color(t.text_secondary));
        }
    });
    ui.add_space(18.0);
    tabs(ui, t, page, mine);
    ui.add_space(16.0);
    match page.tab {
        OrgTab::People => people_tab(ui, t, page, &org, &people, mine, me, waiting, acts),
        OrgTab::Groups => groups_tab(ui, t, state, &org, &people, mine, waiting, acts),
        OrgTab::DesignSystem => design_tab(ui, t, page, &org, waiting, acts),
        OrgTab::Skills => skills_tab(ui, t, page, &org, waiting, acts),
        OrgTab::Activity => activity_tab(ui, t, state, page, &org, &people, acts),
        OrgTab::Settings => settings_tab(ui, t, page, &org, &name, mine, waiting, acts),
    }
    if waiting {
        ui.add_space(8.0);
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
    }
}

/// An organization's mark: its initial on a rounded square in its colour.
fn mark(ui: &mut Ui, org: &str, name: &str, size: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let fill = crate::canvas::comments::author_color(org);
    ui.painter().rect_filled(r, CornerRadius::same((size / 4.5) as u8), fill);
    let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, initial, semibold(size * 0.47), crate::live::text_on(fill));
}

/// No organization yet: what that means here, and the one thing to do about it (make one, or open
/// the admin dashboard, or look again once invited).
fn empty_state(ui: &mut Ui, t: &Tokens, state: &orgs_ui::OrgsUi, page: &mut OrgPage, acts: &mut Vec<Act>) {
    egui::Frame::NONE.fill(t.panel).stroke(Stroke::new(1.0, t.border)).corner_radius(CornerRadius::same(10)).inner_margin(24).show(ui, |ui| {
        ui.set_width(ui.available_width().min(560.0));
        ui.label(RichText::new(tr("You aren't in an organization yet")).font(semibold(15.0)).color(t.text));
        ui.add_space(6.0);
        let say = if state.may_create() {
            tr("Make one for your team, then invite people by email address. Its projects keep your files together, and each one says what members may do with them.")
        } else {
            tr("Organizations are created by your server's administrators. When one of them makes you an owner or someone invites you, the organization shows here.")
        };
        widgets::label(ui, say, t.text_secondary);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if state.may_create() {
                if widgets::button(ui, tr("New organization…"), true, true).clicked() {
                    page.new_org = Some((String::new(), true));
                }
            } else if let Some(url) = state.dashboard()
                && widgets::button(ui, tr("Open admin dashboard"), true, true).clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            if widgets::button(ui, tr("Check again"), false, true).clicked() {
                acts.push(Act::Reload);
            }
        });
    });
}

/// The switcher: the organization shown, as a menu of yours (each with your role in it), then
/// making a new one, or where the server's administrators make them.
fn org_switcher(ui: &mut Ui, t: &Tokens, state: &orgs_ui::OrgsUi, listed: &[&Value], shown: &str, page: &mut OrgPage, acts: &mut Vec<Act>) {
    let galley = ui.painter().layout_no_wrap(shown.to_string(), semibold(20.0), t.text);
    let w = (galley.size().x + 40.0).clamp(140.0, 420.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 36.0), Sense::click());
    let label = trf("Organization: {name}", &[("name", &shown)]);
    a11y::combo(&resp, &label, shown, a11y::menu_open(&resp));
    let resp = resp.on_hover_text(tr("Switch organization"));
    if resp.hovered() {
        ui.painter().rect_filled(r, CornerRadius::same(6), t.hover);
    }
    let text = widgets::elide_font(ui, shown, w - 34.0, semibold(20.0));
    ui.painter().text(pos2(r.min.x + 8.0, r.center().y), egui::Align2::LEFT_CENTER, text, semibold(20.0), t.text);
    icons::paint(ui.painter(), Rect::from_center_size(pos2(r.max.x - 14.0, r.center().y), vec2(14.0, 14.0)), Icon::Chevron, t.icon_secondary);
    focus_ring(ui, t, r, &resp, 6);
    crate::right::menu_popup(&resp).width(260.0).show(|ui| {
        for o in listed {
            let item = format!("{} · {}", o["name"].as_str().unwrap_or_default(), role_label(role_of(o)));
            if crate::right::menu_item(ui, &item, "") {
                if let Some(id) = o["org"].as_str() {
                    acts.push(Act::Select(id.to_string()));
                }
                ui.close();
            }
        }
        ui.separator();
        if state.may_create() {
            if crate::right::menu_item(ui, tr("New organization…"), "") {
                page.new_org = Some((String::new(), true));
                ui.close();
            }
        } else if let Some(url) = state.dashboard() {
            if crate::right::menu_item(ui, tr("Open admin dashboard"), "") {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                ui.close();
            }
        } else {
            ui.add(egui::Label::new(
                RichText::new(tr("Organizations are created by your server's administrators.")).font(regular(11.0)).color(t.text_secondary),
            ));
        }
    });
}

/// The windows the page opens: Invite people, New organization, removing someone and the
/// design system's Component library.
fn windows(ctx: &egui::Context, t: &Tokens, state: &orgs_ui::OrgsUi, page: &mut OrgPage, waiting: bool, acts: &mut Vec<Act>) {
    let detail = state.detail.as_ref().filter(|d| d["org"].as_str() == state.selected.as_deref());
    let mine = detail.map_or(Role::Guest, role_of);
    let org = detail.and_then(|d| d["org"].as_str()).unwrap_or_default().to_string();
    let org_name = detail.and_then(|d| d["name"].as_str()).unwrap_or_default().to_string();
    if let (Some(mut window), Some(design)) = (page.library_window.take(), page.design.clone()) {
        let (mut open, mut close) = (true, false);
        let projects = state.projects.as_deref().unwrap_or_default();
        crate::dialogs::window(tr("Component library"), ctx).open(&mut open).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            let at = LibraryAt { design: &design, projects, org: &org, waiting };
            close = library_window(ui, t, &mut window, &mut page.design_form, &at, acts);
        });
        if open && !close {
            page.library_window = Some(window);
        }
    }
    if let Some(mut window) = page.import.take() {
        let (mut open, mut close) = (true, false);
        let have: Vec<String> = page
            .skills
            .as_ref()
            .and_then(|l| l["skills"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|k| k["name"].as_str().map(str::to_lowercase))
            .collect();
        crate::dialogs::window(tr("Import from Claude Code"), ctx).open(&mut open).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            close = import_window(ui, t, &mut window, &have, &org, acts);
        });
        if open && !close {
            page.import = Some(window);
        }
    }
    if let Some(form) = page.invite.as_mut() {
        let (mut open, mut close) = (true, false);
        let title = trf("Invite people to {org}", &[("org", &org_name)]);
        crate::dialogs::window(&title, ctx).open(&mut open).show(ctx, |ui| {
            ui.set_width(480.0);
            if invite_window(ui, t, form, mine, &org, waiting) {
                close = true;
            }
        });
        if !open || close {
            page.invite = None;
        }
    }
    if let Some((name, focus)) = page.new_org.as_mut() {
        let (mut open, mut close) = (true, false);
        crate::dialogs::window(tr("New organization"), ctx).open(&mut open).show(ctx, |ui| {
            ui.set_width(380.0);
            widgets::label(ui, tr("You become its owner. Then invite people by email address."), t.text_secondary);
            ui.add_space(10.0);
            ui.label(RichText::new(tr("Organization name")).font(semibold(12.0)).color(t.text));
            ui.add_space(4.0);
            let resp = widgets::text_input(ui, Id::unique("org_new_name"), name, 340.0, tr("Acme Design…"));
            a11y::text(&resp, tr("Organization name"), name);
            if std::mem::take(focus) {
                resp.request_focus();
            }
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let clean = name.trim().to_string();
                let make =
                    widgets::button(ui, tr("Create organization"), true, !clean.is_empty() && !waiting).clicked() || (enter && !clean.is_empty());
                if make && !waiting {
                    acts.push(Act::Org("org.create", json!({"name": clean})));
                    close = true;
                }
                if widgets::button(ui, tr("Cancel"), false, true).clicked() {
                    close = true;
                }
            });
        });
        if !open || close {
            page.new_org = None;
        }
    }
    if let Some((email, name)) = page.removing.clone() {
        let (mut open, mut close) = (true, false);
        crate::dialogs::window(tr("Remove from organization"), ctx).open(&mut open).show(ctx, |ui| {
            ui.set_width(380.0);
            let say = trf(
                "Remove {name} from {org}? They lose access to its projects and to what is shared with it.",
                &[("name", &name), ("org", &org_name)],
            );
            widgets::label(ui, &say, t.text);
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if danger_button(ui, t, &trf("Remove {name}", &[("name", &name)]), !waiting).clicked() {
                    acts.push(Act::Org("org.remove", json!({"org": org, "email": email})));
                    close = true;
                }
                let cancel = widgets::button(ui, tr("Cancel"), false, true);
                // Focus comes into the window, on the choice that changes nothing.
                if ui.ctx().memory(|m| m.focused().is_none()) {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    close = true;
                }
            });
        });
        if !open || close {
            page.removing = None;
        }
    }
}

/// A button for an action that can't be undone: the danger colour, named after what it does.
fn danger_button(ui: &mut Ui, t: &Tokens, label: &str, enabled: bool) -> egui::Response {
    // Text that reads on the danger colour in every theme (the contrast the avatars use).
    let text = RichText::new(label).font(semibold(12.0)).color(if enabled { crate::live::text_on(t.danger) } else { t.text_tertiary });
    let fill = if enabled { t.danger } else { t.field };
    let resp = ui.add_enabled(enabled, egui::Button::new(text).fill(fill).corner_radius(CornerRadius::same(6)).min_size(vec2(0.0, widgets::FIELD_H)));
    a11y::named_button(&resp, label);
    resp
}

/// The Invite people window: addresses, the role with what it allows, then what became of each.
/// True when Done was pressed.
fn invite_window(ui: &mut Ui, t: &Tokens, form: &mut InviteForm, mine: Role, org: &str, waiting: bool) -> bool {
    ui.label(RichText::new(tr("Email addresses")).font(semibold(12.0)).color(t.text));
    ui.add_space(4.0);
    let resp = ui.add(
        egui::TextEdit::multiline(&mut form.emails)
            .id(Id::unique("org_invite_emails"))
            .hint_text(tr("ana@company.com, luis@partner.co…"))
            .desired_rows(3)
            .desired_width(f32::INFINITY),
    );
    a11y::text(&resp, tr("Email addresses"), &form.emails);
    if std::mem::take(&mut form.focus) {
        resp.request_focus();
    }
    let (good, bad) = addresses(&form.emails);
    ui.add_space(4.0);
    let hint = if !bad.is_empty() {
        (trf("Not an email address: {words}", &[("words", &bad.join(", "))]), t.danger)
    } else {
        (tr("Separate several with commas or new lines.").to_string(), t.text_secondary)
    };
    widgets::label(ui, &hint.0, hint.1);
    ui.add_space(12.0);
    ui.label(RichText::new(tr("Role")).font(semibold(12.0)).color(t.text));
    ui.add_space(4.0);
    let roles: Vec<Role> = Role::ALL.into_iter().filter(|r| *r != Role::Owner || mine == Role::Owner).collect();
    let labels: Vec<String> = roles.iter().map(|r| role_label(*r)).collect();
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let at = roles.iter().position(|r| *r == form.role).unwrap_or(0);
    if let Some(i) = widgets::segmented_text(ui, &refs, at) {
        form.role = roles[i];
    }
    ui.add_space(4.0);
    widgets::label(ui, orgs_ui::role_blurb(form.role), t.text_secondary);
    ui.add_space(12.0);
    widgets::label(
        ui,
        tr("They join the first time they sign in with that address. People outside your company get a separate email to choose their password."),
        t.text_secondary,
    );
    if !form.results.is_empty() {
        ui.add_space(12.0);
        for (email, result) in &form.results {
            let (mark, text, ink) = match result {
                None => ("…", tr("Sending…").to_string(), t.text_secondary),
                Some(Ok(())) => ("✓", tr("Invited").to_string(), t.text),
                Some(Err(why)) => ("✕", why.clone(), t.danger),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(mark).font(semibold(12.0)).color(ink));
                ui.label(RichText::new(email).font(semibold(12.0)).color(t.text));
                ui.label(RichText::new(text).font(regular(12.0)).color(ink));
            });
        }
    }
    ui.add_space(16.0);
    let mut done = false;
    ui.horizontal(|ui| {
        let busy = waiting || form.results.iter().any(|(_, r)| r.is_none());
        let label = match good.len() {
            0 | 1 => tr("Send invitation").to_string(),
            n => trf("Send {n} invitations", &[("n", &n.to_string())]),
        };
        if widgets::button(ui, &label, true, !good.is_empty() && bad.is_empty() && !busy).clicked() {
            form.results = good.iter().map(|e| (e.clone(), None)).collect();
            form.emails.clear();
            form.org = org.to_string();
        }
        if widgets::button(ui, tr("Done"), false, true).clicked() {
            done = true;
        }
    });
    done
}

/// The tab row: a tab list, each tab a tab node, the chosen one underlined.
fn tabs(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, mine: Role) {
    // The activity is its owners' and admins' to read; the others see the rest.
    let shown = |tab: OrgTab| manages(mine) || tab != OrgTab::Activity;
    if !shown(page.tab) {
        page.tab = OrgTab::People;
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().line_segment([pos2(row.min.x, row.max.y - 0.5), pos2(row.max.x, row.max.y - 0.5)], Stroke::new(1.0, t.border));
    let mut x = row.min.x;
    for (tab, label) in OrgTab::ALL.into_iter().filter(|(tab, _)| shown(*tab)) {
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
    let at = [0.0, 0.44, 0.62, 0.78, 0.95];
    header(ui, t, &[tr("Name"), tr("Role"), tr("Status"), tr("Added")], &at);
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
            // Invited: they haven't signed in with that address yet.
            let (status, ink) = if p["pending"] == true { (tr("Invited"), t.warning) } else { (tr("Has signed in"), t.text_secondary) };
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, ink);
            ui.label(RichText::new(status).font(regular(12.0)).color(t.text));
        });
        cell(ui, r, xs[3], xs[4], |ui| {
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
                if crate::right::menu_item(ui, tr("Remove from organization…"), "") {
                    if !waiting {
                        page.removing = Some((email.clone(), name.clone()));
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
            Some(p) => {
                let others = crate::dialogs::move_to_project::destinations(state);
                return folder_view(ui, t, page, org, p, &others, mine, waiting, acts);
            }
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
                // Its files are asked for again: others may have added some since.
                page.previewed.remove(&id);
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
                    page.previewed.remove(&id);
                    page.folder = Some(id);
                }
            }
        });
        ui.add_space(GAP);
    }
}

/// An open folder: the way back, its name and members' access, then its files as cards that open
/// the file. Each card's menu (its ⋯ button, a secondary click, or Shift+F10) moves the file to
/// another project, and so does dragging it onto one of `others` (the projects files can go into),
/// which show while it is dragged.
#[allow(clippy::too_many_arguments)]
fn folder_view(
    ui: &mut Ui,
    t: &Tokens,
    page: &mut OrgPage,
    org: &str,
    p: &Value,
    others: &[(String, String, u64)],
    mine: Role,
    waiting: bool,
    acts: &mut Vec<Act>,
) {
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
    if let Some((drag, to, to_name)) = crate::dialogs::move_to_project::drop_targets(ui, t, others, &id)
        && !waiting
    {
        acts.push(Act::MoveTo(drag.file, drag.name, to, to_name));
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
                let movable = mine != Role::Guest && others.iter().any(|(o, ..)| *o != id);
                let sense = if movable { Sense::click_and_drag() } else { Sense::click() };
                let (r, resp) = ui.allocate_exact_size(vec2(card_w, 150.0), sense);
                a11y::named_button(&resp, &fname);
                let resp = resp.on_hover_text(tr("Open"));
                if movable {
                    resp.dnd_set_drag_payload(crate::dialogs::move_to_project::FileDrag { file: file.clone(), name: fname.clone() });
                }
                ui.painter().rect_filled(r, CornerRadius::same(10), if resp.hovered() { t.hover } else { t.panel });
                ui.painter().rect_stroke(r, CornerRadius::same(10), Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
                focus_ring(ui, t, r, &resp, 10);
                let preview = Rect::from_min_max(r.min + vec2(12.0, 12.0), pos2(r.max.x - 12.0, r.max.y - 52.0));
                ui.painter().rect_filled(preview, CornerRadius::same(6), t.field);
                match page.thumbs.get(&file) {
                    // The file's picture (its cover, or its first page), whole and centred.
                    Some((_, texture)) => {
                        let size = texture.size_vec2();
                        let fit = (preview.width() / size.x).min(preview.height() / size.y).min(2.0);
                        let shown = Rect::from_center_size(preview.center(), size * fit);
                        ui.painter().image(texture.id(), shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
                    }
                    None => icons::paint(ui.painter(), Rect::from_center_size(preview.center(), vec2(22.0, 22.0)), Icon::Page, t.icon_secondary),
                }
                let shown = widgets::elide_font(ui, &fname, r.width() - 24.0, semibold(12.0));
                ui.painter().text(pos2(r.min.x + 12.0, r.max.y - 42.0), egui::Align2::LEFT_TOP, shown, semibold(12.0), t.text);
                let at = f["updated"].as_u64().or_else(|| f["created"].as_u64()).unwrap_or_default();
                ui.painter().text(pos2(r.min.x + 12.0, r.max.y - 24.0), egui::Align2::LEFT_TOP, updated(at), regular(11.0), t.text_secondary);
                if resp.clicked() && !waiting {
                    acts.push(Act::Project("project.open", json!({"file": file, "org": org, "project": id, "name": fname})));
                }
                if movable {
                    card_menu(ui, t, r, &resp, (org, &id), &file, &fname, waiting, acts);
                }
            }
        });
        ui.add_space(GAP);
    }
}

/// A file card's menu: its ⋯ button in the corner, a secondary click on the card, or Shift+F10
/// with the card focused. Open, and Move to another project….
#[allow(clippy::too_many_arguments)]
fn card_menu(
    ui: &mut Ui,
    t: &Tokens,
    card: Rect,
    resp: &egui::Response,
    at_: (&str, &str),
    file: &str,
    name: &str,
    waiting: bool,
    acts: &mut Vec<Act>,
) {
    let (org, project) = at_;
    let at = Rect::from_min_size(pos2(card.max.x - 40.0, card.min.y + 16.0), vec2(24.0, 24.0));
    let more = ui.interact(at, resp.id.with("more"), Sense::click());
    let label = trf("More for {name}", &[("name", &name)]);
    let open_now = egui::Popup::is_id_open(ui.ctx(), more.id.with("menu"));
    a11y::menu_button(&more, &label, open_now);
    let more = more.on_hover_text(&label);
    if more.hovered() || more.has_focus() || open_now {
        ui.painter().rect_filled(at, CornerRadius::same(5), t.hover);
    }
    if more.has_focus() {
        ui.painter().rect_stroke(at, CornerRadius::same(5), Stroke::new(2.0, t.focus), egui::StrokeKind::Inside);
    }
    icons::paint(ui.painter(), widgets::icon_glyph_rect(at), Icon::Dots, t.icon);
    let keys = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::F10) && i.modifiers.shift);
    let items = |ui: &mut Ui, acts: &mut Vec<Act>| {
        if crate::right::menu_item(ui, tr("Open"), "") {
            if !waiting {
                acts.push(Act::Project("project.open", json!({"file": file, "org": org, "project": project, "name": name})));
            }
            ui.close();
        }
        if crate::right::menu_item(ui, tr("Move to another project…"), "") {
            acts.push(Act::MoveWindow(file.to_string(), name.to_string(), project.to_string()));
            ui.close();
        }
    };
    crate::right::menu_popup(&more).id(more.id.with("menu")).show(|ui| items(ui, acts));
    crate::right::context_popup_or_keys(resp, keys).show(|ui| items(ui, acts));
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
        ui.horizontal(|ui| {
            if widgets::button(ui, tr("Upload .skill…"), true, !waiting && room).clicked() {
                acts.push(Act::UploadSkill(org.to_string()));
            }
            if !cfg!(target_arch = "wasm32") && widgets::button(ui, tr("Import from Claude Code…"), false, !waiting && room).clicked() {
                acts.push(Act::ScanSkills(None));
            }
        });
        ui.add_space(4.0);
        widgets::label(ui, tr("A skill with the same name is replaced."), t.text_secondary);
    } else {
        ui.add_space(8.0);
        widgets::label(ui, tr("Only the organization's owners and admins change them."), t.text_secondary);
    }
}

/// Look for skill folders at `path` (`None`: Claude Code's ~/.claude/skills) and show what was
/// found in the Import from Claude Code window.
fn scan_skills(app: &mut FigApp, path: Option<String>) {
    if let Some(v) = app.run("org.scanSkills", json!({"path": path})) {
        app.ui.home_view.org_page.import = Some(ImportWindow::with(v));
    }
}

/// "12 KB" for a person.
fn kb(bytes: u64) -> String {
    format!("{} KB", bytes.div_ceil(1024).max(1))
}

/// The Import from Claude Code window: the skill folders found, each chosen or not, imported as
/// one; then what became of each. True when it should close.
fn import_window(ui: &mut Ui, t: &Tokens, w: &mut ImportWindow, have: &[String], org: &str, acts: &mut Vec<Act>) -> bool {
    if let Some(results) = &w.results {
        for r in results {
            let name = r["name"].as_str().unwrap_or_default();
            let reason = r["reason"].as_str().unwrap_or_default();
            let (line, color) = match r["status"].as_str() {
                Some("uploaded") => (trf("{name}: uploaded", &[("name", &name)]), t.text),
                Some("replaced") => (trf("{name}: replaced the organization's skill of the same name", &[("name", &name)]), t.text),
                _ => (trf("{name}: not imported. {reason}", &[("name", &name), ("reason", &reason)]), t.danger),
            };
            widgets::label(ui, &line, color);
            let left: Vec<&str> = r["leftOut"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !left.is_empty() {
                widgets::label(ui, &trf("Left out (not text): {files}", &[("files", &left.join(", "))]), t.text_secondary);
            }
            ui.add_space(6.0);
        }
        ui.add_space(8.0);
        return widgets::button(ui, tr("Done"), true, true).clicked();
    }
    let Some(found) = &w.found else {
        widgets::label(ui, tr("Looking for skills…"), t.text_secondary);
        return false;
    };
    let path = found["path"].as_str().unwrap_or_default().to_string();
    let skills: Vec<Value> = found["skills"].as_array().cloned().unwrap_or_default();
    if skills.is_empty() {
        widgets::label(ui, &trf("No Claude Code skills were found in {path}. Choose a folder.", &[("path", &path)]), t.text_secondary);
    } else {
        widgets::label(ui, &trf("Skills in {path}:", &[("path", &path)]), t.text_secondary);
        ui.add_space(8.0);
        egui::ScrollArea::vertical().max_height(320.0).id_salt("import_skills").show(ui, |ui| {
            for k in &skills {
                let name = k["name"].as_str().unwrap_or_default();
                let at = k["path"].as_str().unwrap_or_default().to_string();
                if let Some(error) = k["error"].as_str() {
                    ui.label(RichText::new(name).font(semibold(13.0)).color(t.text_secondary));
                    widgets::label(ui, &trf("Can't be imported: {reason}", &[("reason", &error)]), t.danger);
                    ui.add_space(8.0);
                    continue;
                }
                let on = w.chosen.contains(&at);
                if widgets::checkbox(ui, on, name) {
                    if on {
                        w.chosen.remove(&at);
                    } else {
                        w.chosen.insert(at.clone());
                    }
                }
                let files = k["files"].as_u64().unwrap_or(0).to_string();
                let size = kb(k["bytes"].as_u64().unwrap_or(0));
                let desc = k["description"].as_str().unwrap_or_default();
                widgets::label(ui, &format!("{desc} · {}", trf("{files} files · {size}", &[("files", &files), ("size", &size)])), t.text_secondary);
                if have.contains(&name.to_lowercase()) {
                    widgets::label(ui, tr("Replaces the organization's skill of the same name."), t.text_secondary);
                }
                let left: Vec<&str> = k["leftOut"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if !left.is_empty() {
                    widgets::label(ui, &trf("Left out (not text): {files}", &[("files", &left.join(", "))]), t.text_secondary);
                }
                ui.add_space(8.0);
            }
        });
    }
    ui.add_space(12.0);
    let mut close = false;
    ui.horizontal(|ui| {
        let n = w.chosen.len();
        let label = trf("Import ({n})", &[("n", &n.to_string())]);
        if widgets::button(ui, &label, true, n > 0 && !w.importing).clicked() {
            acts.push(Act::ImportSkills(org.to_string(), path.clone(), w.chosen.iter().cloned().collect()));
        }
        if widgets::button(ui, tr("Choose another folder…"), false, !w.importing).clicked() {
            acts.push(Act::PickSkillFolder);
        }
        if widgets::button(ui, tr("Cancel"), false, true).clicked() {
            close = true;
        }
    });
    if w.importing {
        ui.add_space(6.0);
        widgets::label(ui, tr("Importing…"), t.text_secondary);
    }
    close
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
    let name = v["library"]["name"].as_str().unwrap_or_default();
    if v["library"]["added"].as_bool().unwrap_or(false) {
        trf("Turned on {name} in this file", &[("name", &name)])
    } else {
        tr("This file follows the design system already").to_string()
    }
}

/// The widest the Design system tab's column grows.
const DESIGN_W: f32 = 720.0;

/// The Library window: choosing one of the organization's files as the official library, or
/// uploading a Kligma file into one of its projects to be it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LibraryWindow {
    /// Upload a file (else: choose one of the organization's).
    pub upload: bool,
    /// The project an uploaded file goes into.
    pub project: Option<String>,
}

/// What the Library window works with: the design system as the server answered it, the
/// organization's projects, the organization, and whether a command is on its way.
#[derive(Clone, Copy)]
struct LibraryAt<'a> {
    design: &'a Value,
    projects: &'a [Value],
    org: &'a str,
    waiting: bool,
}

/// Why a documentation address can't be kept, or None when it can (empty included).
pub(crate) fn docs_url_problem(url: &str) -> Option<&'static str> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let host = url.strip_prefix("https://").map(|r| r.split(['/', '?', '#']).next().unwrap_or_default());
    match host {
        Some(h) if h.contains('.') && !h.contains(' ') => None,
        _ => Some(tr_noop("Use a full https:// address, like https://design.example.com.")),
    }
}

/// A section of the tab: a card with its heading and what it is for.
fn design_card(ui: &mut Ui, t: &Tokens, heading: &str, about: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE.fill(t.panel).stroke(Stroke::new(1.0, t.border)).corner_radius(CornerRadius::same(10)).inner_margin(20).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let h = ui.label(RichText::new(heading).font(semibold(14.0)).color(t.text));
        a11y::label(&h, heading);
        ui.add_space(4.0);
        widgets::label(ui, about, t.text_secondary);
        ui.add_space(16.0);
        add(ui);
    });
    ui.add_space(16.0);
}

/// A field's label, above it.
fn field_label(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.label(RichText::new(text).font(semibold(12.0)).color(t.text));
    ui.add_space(4.0);
}

/// A line under a field: its error in the danger colour, else what it is for.
fn field_note(ui: &mut Ui, t: &Tokens, error: Option<&str>, help: &str) {
    ui.add_space(4.0);
    match error {
        Some(e) => widgets::label(ui, e, t.danger),
        None if !help.is_empty() => widgets::label(ui, help, t.text_secondary),
        None => {}
    }
}

/// The Design system tab: what the organization's files follow (its component library, and its
/// documentation and guidelines), in two cards. Owners and admins change it and save the changes
/// at the bottom; everyone else reads it.
fn design_tab(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, org: &str, waiting: bool, acts: &mut Vec<Act>) {
    if page.design_for.as_deref() != Some(org) {
        page.design_for = Some(org.to_string());
        page.design = None;
        page.library_window = None;
        acts.push(Act::Design("org.designSystem", json!({"org": org})));
    }
    let Some(design) = page.design.clone() else {
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        return;
    };
    let width = DESIGN_W.min(ui.available_width());
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        design_column(ui, t, page, &design, org, waiting, acts);
    });
}

/// The Design system tab's column, at most [`DESIGN_W`] wide.
fn design_column(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, design: &Value, org: &str, waiting: bool, acts: &mut Vec<Act>) {
    let editable = design["editable"].as_bool().unwrap_or(false);
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);

    // What it is, and the open file it can be applied to now.
    widgets::label(
        ui,
        tr(
            "What this organization's files follow: its component library and its documentation. Kligma's agent and agents connected over MCP always follow it in the organization's files.",
        ),
        t.text_secondary,
    );
    if !editable {
        ui.add_space(4.0);
        widgets::label(ui, tr("Only the organization's owners and admins change it."), t.text_secondary);
    }
    if let Some((_, name)) = page.open_file.clone().filter(|(o, _)| o == org) {
        ui.add_space(10.0);
        let label = trf("Apply to “{name}”", &[("name", &name)]);
        let resp = widgets::button(ui, &label, false, !waiting).on_hover_text(tr("Turns on the organization's library in this file."));
        if resp.clicked() {
            acts.push(Act::Design("org.applyDesignSystem", json!({"org": org})));
        }
    }
    ui.add_space(20.0);

    design_library(ui, t, page, design, org, waiting, acts);
    design_docs(ui, t, page, editable);
    if editable {
        design_save(ui, t, page, design, org, waiting, acts);
    }
}

/// The Component library card: the official library and what to do with it.
fn design_library(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, design: &Value, org: &str, waiting: bool, acts: &mut Vec<Act>) {
    let editable = design["editable"].as_bool().unwrap_or(false);
    let about = tr("The components, styles and variables the organization's files use. Files opened from its projects turn it on.");
    design_card(ui, t, tr("Component library"), about, |ui| {
        let choices = design["choices"].as_array().cloned().unwrap_or_default();
        let Some(file) = page.design_form.library.clone() else {
            if editable {
                widgets::label(
                    ui,
                    tr(
                        "No official library yet. Choose a file of the organization that publishes components, styles and variables, or upload a Kligma file.",
                    ),
                    t.text,
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if widgets::button(ui, tr("Choose an organization file…"), true, !waiting).clicked() {
                        page.library_window = Some(LibraryWindow::default());
                    }
                    if widgets::button(ui, tr("Upload a Kligma file…"), false, !waiting).clicked() {
                        page.library_window = Some(LibraryWindow { upload: true, project: None });
                    }
                });
            } else {
                widgets::label(ui, tr("No official library yet."), t.text_secondary);
            }
            return;
        };
        let chosen = choices.iter().find(|c| c["file"] == json!(file));
        let name = chosen
            .and_then(|c| c["name"].as_str())
            .or_else(|| (design["library"]["file"] == json!(file)).then(|| design["library"]["name"].as_str()).flatten())
            .map_or_else(|| tr("A file of the organization").to_string(), str::to_string);
        let sub = match chosen.and_then(|c| c["version"].as_u64()) {
            Some(v) => trf("Official library · version {v}", &[("v", &v.to_string())]),
            None => tr("Official library").to_string(),
        };
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 280.0).max(160.0));
                let n = ui.label(RichText::new(&name).font(semibold(13.0)).color(t.text));
                a11y::label(&n, &trf("Official library: {name}", &[("name", &name)]));
                ui.add_space(2.0);
                widgets::label(ui, &sub, t.text_secondary);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if editable {
                    let remove = widgets::button(ui, tr("Remove"), false, !waiting)
                        .on_hover_text(tr("No official library. It is kept when you save the changes."));
                    if remove.clicked() {
                        page.design_form.library = None;
                    }
                    if widgets::button(ui, tr("Change…"), false, !waiting).clicked() {
                        page.library_window = Some(LibraryWindow::default());
                    }
                }
                if widgets::button(ui, tr("Open"), false, !waiting).clicked() {
                    acts.push(Act::Project("project.open", json!({"file": file, "org": org})));
                }
            });
        });
    });
}

/// The Documentation and guidelines card.
fn design_docs(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, editable: bool) {
    let about = tr("Where people read about the design system, and what agents should keep in mind that the rules can't check.");
    design_card(ui, t, tr("Documentation and guidelines"), about, |ui| {
        let f = &mut page.design_form;
        if !editable {
            let url = f.docs_url.clone();
            if url.is_empty() {
                widgets::label(ui, tr("No documentation linked."), t.text_secondary);
            } else {
                let label = if f.docs_label.is_empty() { url.clone() } else { f.docs_label.clone() };
                let link = ui.hyperlink_to(label.clone(), url);
                a11y::link(&link, &label);
            }
            ui.add_space(12.0);
            field_label(ui, t, tr("Guidelines for agents"));
            let empty = f.guidelines.trim().is_empty();
            let text = if empty { tr("No guidelines yet.").to_string() } else { f.guidelines.clone() };
            widgets::label(ui, &text, if empty { t.text_secondary } else { t.text });
            return;
        }
        let width = (ui.available_width() - 80.0).max(200.0);
        field_label(ui, t, tr("Documentation link"));
        ui.horizontal(|ui| {
            let resp = widgets::text_input(ui, Id::unique("org_design_docs_url"), &mut f.docs_url, width, "https://…");
            a11y::text(&resp, tr("Documentation link"), &f.docs_url);
            if docs_url_problem(&f.docs_url).is_none() && !f.docs_url.trim().is_empty() {
                let open = ui.hyperlink_to(tr("Open"), f.docs_url.trim());
                a11y::link(&open, tr("Open the documentation"));
            }
        });
        field_note(ui, t, docs_url_problem(&f.docs_url).map(tr), tr("A web page or document anyone in the organization can open."));
        ui.add_space(12.0);
        field_label(ui, t, tr("Link name (optional)"));
        let resp = widgets::text_input(ui, Id::unique("org_design_docs_label"), &mut f.docs_label, width, tr("Brand guide…"));
        a11y::text(&resp, tr("Link name (optional)"), &f.docs_label);
        field_note(ui, t, None, tr("Shown instead of the address."));
        ui.add_space(12.0);
        field_label(ui, t, tr("Guidelines for agents"));
        let resp = ui.add(
            egui::TextEdit::multiline(&mut f.guidelines)
                .id(Id::unique("org_design_guidelines"))
                .hint_text(tr("Friendly, plain language. Generous white space: 24 px between sections. One primary button per screen…"))
                .desired_rows(5)
                .desired_width(f32::INFINITY)
                .char_limit(figcraft_engine::org_design::MAX_ORG_GUIDELINES),
        );
        a11y::text(&resp, tr("Guidelines for agents"), &f.guidelines);
        field_note(ui, t, None, tr("Markdown. Tone, layout principles, what to avoid: agents read it before they design or build."));
    });
}

/// Saving and discarding the tab's changes.
fn design_save(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, design: &Value, org: &str, waiting: bool, acts: &mut Vec<Act>) {
    let saved = DesignForm::from(design);
    let changed = page.design_form != saved;
    let bad = docs_url_problem(&page.design_form.docs_url).is_some();
    ui.horizontal(|ui| {
        let can_save = changed && !bad && !waiting;
        let save = widgets::button(ui, tr("Save changes"), true, can_save);
        if !can_save {
            a11y::disabled(&save);
        }
        let save = if !changed {
            save.on_disabled_hover_text(tr("Nothing to save: no changes yet."))
        } else if bad {
            save.on_disabled_hover_text(tr("Fix the fields marked in red first."))
        } else {
            save
        };
        if save.clicked() {
            let f = &page.design_form;
            acts.push(Act::Design(
                "org.setDesignSystem",
                json!({"org": org, "library": f.library, "docsUrl": f.docs_url.trim(), "docsLabel": f.docs_label.trim(), "guidelines": f.guidelines}),
            ));
        }
        let discard = widgets::button(ui, tr("Discard"), false, changed && !waiting);
        if !(changed && !waiting) {
            a11y::disabled(&discard);
        }
        if discard.clicked() {
            page.design_form = saved.clone();
        }
        if changed {
            let note = ui.label(RichText::new(tr("Unsaved changes")).font(regular(11.0)).color(t.warning));
            a11y::status(&note, tr("Unsaved changes"), "");
        }
    });
}

/// The Library window: choose one of the organization's files with a library (the form takes it,
/// saved with the rest), or upload a Kligma file into one of its projects (the official library on
/// the server at once). True when it should close.
fn library_window(ui: &mut Ui, t: &Tokens, window: &mut LibraryWindow, form: &mut DesignForm, at: &LibraryAt<'_>, acts: &mut Vec<Act>) -> bool {
    let LibraryAt { design, projects, org, waiting } = *at;
    let mut close = false;
    let modes = [tr("Choose an organization file"), tr("Upload a Kligma file")];
    if let Some(i) = widgets::segmented_text(ui, &modes, usize::from(window.upload)) {
        window.upload = i == 1;
    }
    ui.add_space(14.0);
    if !window.upload {
        let choices = design["choices"].as_array().cloned().unwrap_or_default();
        if choices.is_empty() {
            widgets::label(
                ui,
                tr(
                    "No file of the organization publishes a library yet. Publish a file's library and move the file into one of the projects, or upload a Kligma file.",
                ),
                t.text_secondary,
            );
        } else {
            widgets::label(ui, tr("Files in the organization's projects that publish components, styles or variables:"), t.text_secondary);
            ui.add_space(8.0);
            for c in &choices {
                let file = c["file"].as_str().unwrap_or_default().to_string();
                let name = c["name"].as_str().unwrap_or_default().to_string();
                let on = form.library.as_deref() == Some(file.as_str());
                let label = match c["version"].as_u64() {
                    Some(v) => trf("{name} · version {v}", &[("name", &name), ("v", &v.to_string())]),
                    None => name.clone(),
                };
                let resp =
                    ui.add_sized([ui.available_width(), 32.0], egui::Button::selectable(on, RichText::new(&label).font(regular(12.0)).color(t.text)));
                a11y::radio(&resp, &label, on);
                if resp.clicked() {
                    form.library = Some(file);
                    close = true;
                }
                ui.add_space(4.0);
            }
            ui.add_space(4.0);
            widgets::label(ui, tr("The choice is kept when you save the design system."), t.text_secondary);
        }
    } else {
        let named: Vec<(String, String)> =
            projects.iter().filter_map(|p| Some((p["project"].as_str()?.to_string(), p["name"].as_str().unwrap_or_default().to_string()))).collect();
        if named.is_empty() {
            widgets::label(ui, tr("Make a project first: the uploaded file goes into one."), t.text_secondary);
        } else {
            if window.project.as_ref().is_none_or(|p| !named.iter().any(|(id, _)| id == p)) {
                window.project = named.first().map(|(id, _)| id.clone());
            }
            let project = window.project.clone().unwrap_or_default();
            let shown = named.iter().find(|(id, _)| *id == project).map(|(_, n)| n.clone()).unwrap_or_default();
            field_label(ui, t, tr("Project it goes into"));
            let resp = widgets::dropdown(ui, &shown, 260.0, None);
            a11y::combo(&resp, tr("Project it goes into"), &shown, a11y::menu_open(&resp));
            crate::right::menu_popup(&resp).show(|ui| {
                for (id, name) in &named {
                    if crate::right::menu_item(ui, name, "") {
                        window.project = Some(id.clone());
                        ui.close();
                    }
                }
            });
            ui.add_space(8.0);
            widgets::label(
                ui,
                tr(
                    "Its components, styles and variables are published as the library, and it becomes the official one right away. A file without any stays in the project and isn't official.",
                ),
                t.text_secondary,
            );
            ui.add_space(14.0);
            if widgets::button(ui, tr("Choose file and upload…"), true, !waiting).clicked() {
                acts.push(Act::UploadDesign(org.to_string(), project));
                close = true;
            }
        }
    }
    ui.add_space(14.0);
    if widgets::button(ui, tr("Cancel"), false, true).clicked() {
        close = true;
    }
    close
}

#[allow(clippy::too_many_arguments)]
fn settings_tab(ui: &mut Ui, t: &Tokens, page: &mut OrgPage, org: &str, name: &str, mine: Role, waiting: bool, acts: &mut Vec<Act>) {
    if manages(mine) {
        ui.label(RichText::new(tr("Organization name")).font(semibold(12.0)).color(t.text));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let text = page.rename.get_or_insert_with(|| name.to_string());
            let resp = widgets::text_input(ui, Id::unique("org_rename"), text, 280.0, tr("Organization name"));
            a11y::text(&resp, tr("Organization name"), text);
            let new = text.trim().to_string();
            if widgets::button(ui, tr("Save name"), false, !new.is_empty() && new != name && !waiting).clicked() {
                acts.push(Act::Org("org.rename", json!({"org": org, "name": new})));
                page.rename = None;
            }
        });
        ui.add_space(28.0);
    }
    // Leaving and deleting, apart from everything else.
    ui.label(RichText::new(tr("Danger zone")).font(semibold(12.0)).color(t.danger));
    ui.add_space(8.0);
    egui::Frame::NONE.stroke(Stroke::new(1.0, t.danger)).corner_radius(CornerRadius::same(8)).inner_margin(16).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 200.0).max(200.0));
                ui.label(RichText::new(tr("Leave organization")).font(semibold(12.0)).color(t.text));
                widgets::label(ui, tr("You lose access to its projects and to what is shared with it. Someone must invite you again to come back."), t.text_secondary);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(ui, tr("Leave organization"), false, !waiting).clicked() {
                    acts.push(Act::Org("org.leave", json!({"org": org})));
                }
            });
        });
        if mine != Role::Owner {
            return;
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 200.0).max(200.0));
                ui.label(RichText::new(tr("Delete organization")).font(semibold(12.0)).color(t.text));
                widgets::label(ui, tr("Deletes its projects, groups and invitations for everyone. Files in its projects go back to their owners. This can't be undone."), t.text_secondary);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !page.confirm_delete && danger_button(ui, t, tr("Delete organization…"), !waiting).clicked() {
                    page.confirm_delete = true;
                    page.focus_delete = true;
                    page.delete_typed.clear();
                }
            });
        });
        if page.confirm_delete {
            ui.add_space(12.0);
            let ask = trf("Type {name} to confirm.", &[("name", &name)]);
            widgets::label(ui, &ask, t.text);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let resp = widgets::text_input(ui, Id::unique("org_delete_name"), &mut page.delete_typed, 260.0, name);
                a11y::text(&resp, &ask, &page.delete_typed);
                if std::mem::take(&mut page.focus_delete) {
                    resp.request_focus();
                }
                let matches = page.delete_typed.trim() == name.trim();
                if danger_button(ui, t, &trf("Delete {name}", &[("name", &name)]), matches && !waiting).clicked() {
                    acts.push(Act::Org("org.delete", json!({"org": org})));
                    page.confirm_delete = false;
                    page.delete_typed.clear();
                }
                if widgets::button(ui, tr("Cancel"), false, true).clicked() {
                    page.confirm_delete = false;
                    page.delete_typed.clear();
                }
            });
        }
    });
}
