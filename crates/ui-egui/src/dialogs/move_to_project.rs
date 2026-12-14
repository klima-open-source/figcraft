//! Move to project: put a file in one of your organization's projects, or move it to another one.
//!
//! New files are made on this computer; a file goes online when it goes into a project. The window
//! opens from File › Move to project… (the open tab's file: `project.moveOpenFile`, which uploads a
//! file on this computer first) and from a file card's menu in Home › Projects (a file on the
//! server: `project.moveFile`). Dragging a card onto another project's folder moves it without the
//! window ([`move_file`]).
//!
//! The organizations and projects listed are the ones Home › Projects shows
//! ([`crate::dialogs::orgs_ui`]), asked for here when Home hasn't yet: picking another organization
//! shows it there too.

use egui::{Context, CornerRadius, Id, Rect, RichText, Sense, Stroke, vec2};
use figcraft_engine::orgs::Role;
use serde_json::{Value, json};

use super::orgs_ui;
use crate::FigApp;
use crate::a11y;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{Tokens, regular, semibold};
use crate::widgets;

/// The file the window moves.
#[derive(Clone, Debug, PartialEq)]
pub enum MoveWhat {
    /// The open tab's file (`local`: on this computer, so it is uploaded).
    OpenTab { name: String, local: bool },
    /// A file on the server, in project `from` of the organization shown.
    OnServer { file: String, name: String, from: String },
}

/// The Move to project window.
#[derive(Clone, Debug, PartialEq)]
pub struct MoveToProject {
    pub what: MoveWhat,
    /// The project chosen (its id).
    pub chosen: Option<String>,
    /// Focus goes into the window once.
    focus: bool,
}

impl MoveToProject {
    fn new(what: MoveWhat) -> Self {
        MoveToProject { what, chosen: None, focus: true }
    }

    fn name(&self) -> &str {
        match &self.what {
            MoveWhat::OpenTab { name, .. } | MoveWhat::OnServer { name, .. } => name,
        }
    }

    fn from(&self) -> Option<&str> {
        match &self.what {
            MoveWhat::OnServer { from, .. } => Some(from),
            MoveWhat::OpenTab { .. } => None,
        }
    }
}

/// File › Move to project…: the open tab's file.
pub(crate) fn open_for_tab(app: &mut FigApp) {
    let Ok(ds) = app.session.ds() else { return };
    if ds.branch_of.is_some() {
        app.toast(tr("This tab shows a branch: move its main file instead"));
        return;
    }
    let live = app.session.live_of(ds.uid);
    let local = live.org_file.is_none() && live.published.is_none();
    let name = ds.doc.name.clone();
    app.ui.move_to_project = Some(MoveToProject::new(MoveWhat::OpenTab { name, local }));
}

/// A file card's Move to another project…: `file` on the server, now in project `from`.
pub(crate) fn open_for_file(app: &mut FigApp, file: String, name: String, from: String) {
    app.ui.move_to_project = Some(MoveToProject::new(MoveWhat::OnServer { file, name, from }));
}

/// Move `file` (named `name`) on the server into project `project` (named `to`) of the
/// organization shown; then the folders again.
pub(crate) fn move_file(app: &mut FigApp, ctx: &Context, file: &str, name: &str, project: &str, to: &str) {
    let Some(o) = app.ui.orgs.as_ref() else { return };
    let Some(org) = o.selected.clone() else { return };
    let params = json!({"server": o.server, "file": file, "org": org, "project": project});
    let said = trf("Moved {name} to {project}", &[("name", &name), ("project", &to)]);
    app.run_background(
        ctx,
        "project.moveFile",
        params,
        Box::new(move |app, ctx, _| {
            app.toast(said);
            orgs_ui::moved(app, ctx);
        }),
    );
}

/// The projects of the organization shown that a file can go into: `(id, name, files)`.
pub(crate) fn destinations(o: &orgs_ui::OrgsUi) -> Vec<(String, String, u64)> {
    o.projects
        .iter()
        .flatten()
        .filter(|p| p["yours"].as_str() == Some("edit"))
        .filter_map(|p| {
            Some((p["project"].as_str()?.to_string(), p["name"].as_str().unwrap_or_default().to_string(), p["files"].as_u64().unwrap_or(0)))
        })
        .collect()
}

/// What the window asks for when it is done.
enum Done {
    Close,
    Move { project: String, to: String },
    Org(String),
}

/// Draw the window while it is open.
pub(crate) fn dialog(app: &mut FigApp, ctx: &Context) {
    let Some(mut w) = app.ui.move_to_project.take() else { return };
    let account = crate::home::org_admin::account(app);
    // Its organizations and projects are Home › Projects' (asked for now if Home hasn't).
    if let Some((server, email)) = &account
        && app.ui.orgs.as_ref().is_none_or(|o| &o.server != server || &o.account != email)
    {
        crate::dialogs::orgs_start(app, ctx, server);
    }
    let t = Tokens::get(ctx);
    let waiting = app.session.waiting_for("project.moveOpenFile") || app.session.waiting_for("project.moveFile");
    let mut open = true;
    let mut done = None;
    crate::dialogs::window(tr("Move to project"), ctx).open(&mut open).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        done = body(ui, &t, &mut w, app.ui.orgs.as_ref().filter(|_| account.is_some()), waiting);
    });
    match done {
        Some(Done::Close) => return,
        Some(Done::Org(org)) => {
            w.chosen = None;
            orgs_ui::select(app, ctx, &org);
        }
        Some(Done::Move { project, to }) => {
            start(app, ctx, &w, &project, &to);
            return;
        }
        None => {}
    }
    if open {
        app.ui.move_to_project = Some(w);
    }
}

/// Send the move the window describes.
fn start(app: &mut FigApp, ctx: &Context, w: &MoveToProject, project: &str, to: &str) {
    match &w.what {
        MoveWhat::OnServer { file, name, .. } => move_file(app, ctx, file, name, project, to),
        MoveWhat::OpenTab { name, local } => {
            let Some(o) = app.ui.orgs.as_ref() else { return };
            let Some(org) = o.selected.clone() else { return };
            let params = json!({"server": o.server, "org": org, "project": project});
            let said = if *local {
                trf("{name} is in {project} now, on the server: everyone in the project can open it", &[("name", &name), ("project", &to)])
            } else {
                trf("Moved {name} to {project}", &[("name", &name), ("project", &to)])
            };
            app.run_background(
                ctx,
                "project.moveOpenFile",
                params,
                Box::new(move |app, ctx, _| {
                    app.toast(said);
                    orgs_ui::moved(app, ctx);
                }),
            );
        }
    }
}

fn body(ui: &mut egui::Ui, t: &Tokens, w: &mut MoveToProject, orgs: Option<&orgs_ui::OrgsUi>, waiting: bool) -> Option<Done> {
    let name = w.name().to_string();
    widgets::label(ui, &trf("Where should {name} go?", &[("name", &name)]), t.text);
    if let MoveWhat::OpenTab { local: true, .. } = w.what {
        ui.add_space(4.0);
        widgets::label(
            ui,
            tr(
                "It is on this computer now. In a project it is kept on the server and opens live, for everyone in the project; the file on disk stays as it was last saved.",
            ),
            t.text_secondary,
        );
    }
    ui.add_space(12.0);
    let Some(o) = orgs else {
        widgets::label(ui, tr("Sign in first (Sign in, in Home) to put files in your organization's projects."), t.text_secondary);
        return close_row(ui);
    };
    let Some(list) = o.orgs.as_ref() else {
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        return close_row(ui);
    };
    let mine: Vec<&Value> = list.iter().filter(|v| v["role"].as_str().and_then(Role::parse).is_some_and(|r| r != Role::Guest)).collect();
    if mine.is_empty() {
        widgets::label(ui, tr("You aren't in an organization yet. Its projects show here once you are."), t.text_secondary);
        return close_row(ui);
    }
    let mut done = None;
    // The organization, when there are several (a file card's file stays in its own).
    if mine.len() > 1 && w.from().is_none() {
        let shown = mine.iter().find(|v| v["org"].as_str() == o.selected.as_deref()).and_then(|v| v["name"].as_str()).unwrap_or_default();
        ui.label(RichText::new(tr("Organization")).font(semibold(12.0)).color(t.text));
        ui.add_space(4.0);
        let resp = widgets::dropdown(ui, shown, 380.0, None);
        a11y::combo(&resp, tr("Organization"), shown, a11y::menu_open(&resp));
        crate::right::menu_popup(&resp).show(|ui| {
            for v in &mine {
                let (id, label) = (v["org"].as_str().unwrap_or_default(), v["name"].as_str().unwrap_or_default());
                if crate::right::menu_item(ui, label, "") {
                    if o.selected.as_deref() != Some(id) {
                        done = Some(Done::Org(id.to_string()));
                    }
                    ui.close();
                }
            }
        });
        ui.add_space(10.0);
    }
    ui.label(RichText::new(tr("Project")).font(semibold(12.0)).color(t.text));
    ui.add_space(4.0);
    if o.projects.is_none() {
        widgets::label(ui, tr("Asking the server…"), t.text_secondary);
        return done.or_else(|| close_row(ui));
    }
    let projects = destinations(o);
    if projects.is_empty() {
        widgets::label(ui, tr("There is no project you can add files to. Make one in Home › Projects."), t.text_secondary);
        return done.or_else(|| close_row(ui));
    }
    let mut enter = false;
    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        for (i, (id, pname, files)) in projects.iter().enumerate() {
            let here = w.from() == Some(id.as_str());
            let on = w.chosen.as_deref() == Some(id.as_str());
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), if here { Sense::hover() } else { Sense::click() });
            let label = if here { trf("{project} (here now)", &[("project", pname)]) } else { pname.clone() };
            a11y::radio(&resp, &label, on);
            if !here && std::mem::take(&mut w.focus) && (on || i == 0 || w.chosen.is_none()) {
                resp.request_focus();
            }
            let fill = if on {
                t.selected_row
            } else if resp.hovered() || resp.has_focus() {
                t.hover
            } else {
                egui::Color32::TRANSPARENT
            };
            ui.painter().rect_filled(r, CornerRadius::same(6), fill);
            if resp.has_focus() {
                ui.painter().rect_stroke(r, CornerRadius::same(6), Stroke::new(2.0, t.focus), egui::StrokeKind::Inside);
            }
            let color = if here { t.text_tertiary } else { t.text };
            icons::paint(ui.painter(), Rect::from_center_size(r.left_center() + vec2(18.0, 0.0), vec2(16.0, 16.0)), Icon::Folder, t.icon_secondary);
            let shown = widgets::elide_font(ui, &label, r.width() - 140.0, regular(13.0));
            ui.painter().text(r.left_center() + vec2(36.0, 0.0), egui::Align2::LEFT_CENTER, shown, regular(13.0), color);
            let count = crate::i18n::trn("{n} files", *files as usize, &[]);
            ui.painter().text(r.right_center() - vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, count, regular(11.0), t.text_secondary);
            if on {
                icons::paint(ui.painter(), Rect::from_center_size(r.right_center() - vec2(80.0, 0.0), vec2(14.0, 14.0)), Icon::Check, t.accent);
            }
            if resp.clicked() {
                w.chosen = Some(id.clone());
            }
            // Enter on a project chooses it and moves.
            if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !here {
                w.chosen = Some(id.clone());
                enter = true;
            }
        }
    });
    ui.add_space(14.0);
    let chosen = w.chosen.as_ref().and_then(|c| projects.iter().find(|(id, ..)| id == c)).cloned();
    ui.horizontal(|ui| {
        let label = match &chosen {
            Some((_, pname, _)) => trf("Move to {project}", &[("project", pname)]),
            None => tr("Move").to_string(),
        };
        let go = widgets::button(ui, &label, true, chosen.is_some() && !waiting).clicked() || enter;
        if go
            && !waiting
            && let Some((id, pname, _)) = chosen.clone()
        {
            done = Some(Done::Move { project: id, to: pname });
        }
        if widgets::button(ui, tr("Cancel"), false, true).clicked() {
            done = Some(Done::Close);
        }
    });
    done
}

fn close_row(ui: &mut egui::Ui) -> Option<Done> {
    ui.add_space(14.0);
    let resp = widgets::button(ui, tr("Close"), false, true);
    if ui.ctx().memory(|m| m.focused().is_none()) {
        resp.request_focus();
    }
    resp.clicked().then_some(Done::Close)
}

/// A file card being dragged in Home › Projects, onto another project's folder.
#[derive(Clone, Debug)]
pub(crate) struct FileDrag {
    pub file: String,
    pub name: String,
}

/// While a file card is dragged in an open folder: the other projects as places to drop it. A drop
/// moves the file there.
pub(crate) fn drop_targets(ui: &mut egui::Ui, t: &Tokens, projects: &[(String, String, u64)], here: &str) -> Option<(FileDrag, String, String)> {
    if !egui::DragAndDrop::has_payload_of_type::<FileDrag>(ui.ctx()) {
        return None;
    }
    let mut dropped = None;
    ui.add_space(8.0);
    widgets::label(ui, tr("Drop the file on a project to move it there"), t.text_secondary);
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        for (id, pname, _) in projects.iter().filter(|(id, ..)| id != here) {
            let font = semibold(12.0);
            let width = ui.fonts_mut(|f| f.layout_no_wrap(pname.clone(), font.clone(), t.text).size().x) + 46.0;
            let (r, resp) = ui.allocate_exact_size(vec2(width.min(260.0), 34.0), Sense::hover());
            let over = resp.dnd_hover_payload::<FileDrag>().is_some();
            ui.painter().rect_filled(r, CornerRadius::same(8), if over { t.selected_row } else { t.panel });
            ui.painter().rect_stroke(
                r,
                CornerRadius::same(8),
                Stroke::new(if over { 2.0 } else { 1.0 }, if over { t.accent } else { t.border }),
                egui::StrokeKind::Inside,
            );
            icons::paint(ui.painter(), Rect::from_center_size(r.left_center() + vec2(16.0, 0.0), vec2(16.0, 16.0)), Icon::Folder, t.icon_secondary);
            let shown = widgets::elide_font(ui, pname, r.width() - 40.0, font.clone());
            ui.painter().text(r.left_center() + vec2(30.0, 0.0), egui::Align2::LEFT_CENTER, shown, font, t.text);
            if let Some(payload) = resp.dnd_release_payload::<FileDrag>() {
                dropped = Some(((*payload).clone(), id.clone(), pname.clone()));
            }
        }
    });
    ui.add_space(4.0);
    dropped
}

/// The name of a file card being dragged, next to the pointer.
pub(crate) fn drag_ghost(ctx: &Context, t: &Tokens) {
    let Some(drag) = egui::DragAndDrop::payload::<FileDrag>(ctx) else { return };
    let Some(at) = ctx.pointer_interact_pos() else { return };
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("file_drag_ghost")));
    let font = semibold(12.0);
    let galley = painter.layout_no_wrap(drag.name.clone(), font, t.text);
    let r = Rect::from_min_size(at + vec2(14.0, 10.0), galley.size() + vec2(36.0, 14.0));
    painter.rect_filled(r, CornerRadius::same(6), t.panel);
    painter.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    icons::paint(&painter, Rect::from_center_size(r.left_center() + vec2(14.0, 0.0), vec2(14.0, 14.0)), Icon::Page, t.icon_secondary);
    painter.galley(r.min + vec2(28.0, 7.0), galley, t.text);
}
