//! Home › Recents: the organization files opened on this computer (`project.recent`), above the
//! files on disk. Each card names the file as it is called now: the engine follows renames in the
//! open file and in every project listing, and while Recents shows, the files' projects are asked
//! for their names every [`REFRESH`] seconds, so a file someone else renamed shows its new name here
//! too. A click opens the file live (`project.open`); its menu (a secondary click or Shift+F10)
//! also removes it from the list.

use egui::{Rect, Sense, Ui, pos2, vec2};
use serde_json::json;

use crate::FigApp;
use crate::a11y;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{Tokens, regular, semibold};
use crate::widgets;

/// How often the names are asked for while Recents shows (seconds).
pub(crate) const REFRESH: f64 = 30.0;

/// What Recents keeps about the organization files between frames.
#[derive(Debug, Default)]
pub struct OrgRecents {
    /// When their names were last asked for (the frame's time), for the account asked about.
    asked: Option<(f64, String)>,
}

/// Ask the files' projects for their names when it is time (signed in on the sharing server).
fn refresh(app: &mut FigApp, ui: &Ui, server: &str) {
    let now = ui.input(|i| i.time);
    let due = match &app.ui.home_view.org_recents.asked {
        Some((at, asked)) => asked != server || now - at >= REFRESH,
        None => true,
    };
    if due {
        app.ui.home_view.org_recents.asked = Some((now, server.to_string()));
        app.run_background_quiet(ui.ctx(), "project.recent", json!({"server": server, "refresh": true}), Box::new(|_, _, _| {}));
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(REFRESH));
}

/// The project's name, when Home › Projects has the organization's projects.
fn project_name(app: &FigApp, org: &str, project: &str) -> Option<String> {
    let o = app.ui.orgs.as_ref()?;
    o.projects
        .iter()
        .flatten()
        .filter(|p| p["org"].as_str() == Some(org))
        .find(|p| p["project"].as_str() == Some(project))
        .and_then(|p| p["name"].as_str().map(str::to_string))
}

/// The organization files row of Recents (nothing when there are none, or when not signed in).
pub(crate) fn row(app: &mut FigApp, ui: &mut Ui, t: &Tokens) {
    let Some((server, _)) = super::org_admin::account(app) else { return };
    let files: Vec<_> = app.session.prefs.recent_org_files.iter().filter(|r| r.server == server).cloned().collect();
    if files.is_empty() {
        return;
    }
    refresh(app, ui, &server);
    super::subheading(ui, t, tr("In your organization"));
    let mut open = None;
    let mut forget = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
        for f in files.iter().take(8) {
            let name = if f.name.is_empty() { tr("Untitled").to_string() } else { f.name.clone() };
            let place = project_name(app, &f.org, &f.project);
            let ago = crate::canvas::comments::ago(f.opened);
            let sub = match (&place, ago.is_empty()) {
                (Some(p), false) => trf("{project} · opened {ago} ago", &[("project", p), ("ago", &ago)]),
                (Some(p), true) => p.clone(),
                (None, false) => trf("Opened {ago} ago", &[("ago", &ago)]),
                (None, true) => String::new(),
            };
            let (r, resp) = ui.allocate_exact_size(vec2(260.0, 64.0), Sense::click());
            a11y::named_button(&resp, &name);
            let resp = resp.on_hover_text(if sub.is_empty() { name.clone() } else { format!("{name}\n{sub}") });
            super::card_frame(ui, t, r, &resp);
            let ir = Rect::from_min_size(pos2(r.min.x + 14.0, r.center().y - 14.0), vec2(28.0, 28.0));
            ui.painter().rect_filled(ir, egui::CornerRadius::same(6), t.field);
            icons::paint(ui.painter(), ir.shrink(6.0), Icon::Page, t.icon_secondary);
            let text_w = r.width() - 66.0;
            let shown = widgets::elide_font(ui, &name, text_w, semibold(12.0));
            ui.painter().text(pos2(r.min.x + 54.0, r.center().y - 8.0), egui::Align2::LEFT_CENTER, shown, semibold(12.0), t.text);
            let sub_shown = widgets::elide_font(ui, &sub, text_w, regular(11.0));
            ui.painter().text(pos2(r.min.x + 54.0, r.center().y + 9.0), egui::Align2::LEFT_CENTER, sub_shown, regular(11.0), t.text_secondary);
            if resp.clicked() {
                open = Some(f.clone());
            }
            let keys = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::F10) && i.modifiers.shift);
            crate::right::context_popup_or_keys(&resp, keys).show(|ui| {
                if crate::right::menu_item(ui, tr("Open"), "") {
                    open = Some(f.clone());
                    ui.close();
                }
                if crate::right::menu_item(ui, tr("Remove from recents"), "") {
                    forget = Some(f.file.clone());
                    ui.close();
                }
            });
        }
    });
    if let Some(f) = open {
        let params = json!({"server": server, "file": f.file, "org": f.org, "project": f.project, "name": f.name});
        app.run_background(
            ui.ctx(),
            "project.open",
            params,
            Box::new(|app, _, v| {
                // Shown now when its tab is there; else once it is live (`home::opened_join`).
                if v["alreadyOpen"] == true || v["fromCopy"] == true {
                    app.ui.home = false;
                } else {
                    app.ui.live.home_join = v["session"].as_u64();
                }
            }),
        );
    }
    if let Some(file) = forget {
        app.run("project.forgetRecent", json!({"server": server, "file": file}));
    }
}
