//! The local project library's keeping ([`figcraft_engine::projects`]): saving it, what reading it
//! at startup found, and the questions when another window changed it or it can't be kept at quit.
//!
//! In Kligma the home screen has no local folders: projects are the organization's, on the server
//! (Home › Projects, [`crate::home::org_admin`]), so every file put in one is online. The library is
//! still kept for the `projects.*` commands, which a build that shows it may use.

use egui::Id;
use serde_json::{Value, json};

use crate::FigApp;
use crate::i18n::{tr, trf, trn};
use crate::theme::Tokens;
use crate::widgets;

/// How long a failed save waits before it is tried again (seconds).
const RETRY_SECS: f64 = 10.0;

/// The library's own state on the home screen.
#[derive(Default)]
pub struct ProjectsUi {
    /// When saving the library last failed (input time), so it isn't tried every frame.
    failed: Option<f64>,
    /// Another app window saved the library since this one read it: which one to keep is asked,
    /// and nothing is saved meanwhile.
    pub changed: bool,
    /// Closing the last window couldn't keep the library's changes: why, while that is asked.
    pub quit_unsaved: Option<String>,
    /// The person chose to quit without them.
    pub quit_anyway: bool,
}

/// Why the library wasn't kept ([`crate::Services::save_projects`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectsNotSaved {
    /// It couldn't be written, or mustn't be: why.
    Failed(String),
    /// Another app window saved it since this one last read or kept it: nothing was written.
    Changed,
}

impl ProjectsNotSaved {
    /// What to tell the person.
    pub fn why(&self) -> String {
        match self {
            ProjectsNotSaved::Failed(why) => why.clone(),
            ProjectsNotSaved::Changed => tr("another Kligma window changed them after this one read them").to_string(),
        }
    }
}

/// What reading the library at startup found (the desktop app tells the user).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectsNotice {
    /// References that pointed nowhere were repaired; the file as it was is kept at `kept`.
    Repaired { fixes: usize, kept: Option<String> },
    /// The library came back from its last good copy (the damaged file is kept at `kept`).
    Restored { kept: Option<String> },
    /// The library was damaged and had no good copy: it starts empty (the file is kept at `kept`).
    Damaged { kept: Option<String> },
    /// The library's file couldn't be read: it is left alone and nothing is saved over it.
    Unreadable { error: String },
    /// References were repaired but the file as it was couldn't be copied aside, so the repaired
    /// library is never saved over it.
    Unprotected { fixes: usize, error: String },
}

impl FigApp {
    /// Tell the user what reading the library found, if anything.
    pub fn note_projects(&mut self, notice: Option<&ProjectsNotice>) {
        let Some(notice) = notice else { return };
        let kept = |k: &Option<String>| k.clone().unwrap_or_default();
        let msg = match notice {
            ProjectsNotice::Repaired { fixes, kept: k } => {
                trn("Your folders had {n} broken references: they were repaired (the original file is kept at {path})", *fixes, &[("path", &kept(k))])
            }
            ProjectsNotice::Restored { kept: k } => {
                trf("Your folders and favorites were restored from their last good copy (the damaged file is kept at {path})", &[("path", &kept(k))])
            }
            ProjectsNotice::Damaged { kept: k } => trf(
                "Your folders and favorites couldn't be read and start empty; no file was deleted (the damaged file is kept at {path})",
                &[("path", &kept(k))],
            ),
            ProjectsNotice::Unreadable { error } => {
                trf("Your folders and favorites couldn't be read, so changes to them won't be saved: {error}", &[("error", error)])
            }
            ProjectsNotice::Unprotected { fixes, error } => trn(
                "Your folders had {n} broken references: they were repaired, but the original file couldn't be kept aside, so changes won't be saved: {error}",
                *fixes,
                &[("error", error)],
            ),
        };
        self.toast(msg);
    }

    /// Keep the library when it changed. A failure is said once and tried again a little later;
    /// a library another window saved meanwhile is asked about ([`changed_question`]).
    pub(crate) fn save_projects(&mut self) {
        let state = &self.ui.home_view.projects;
        if !self.session.projects.unsaved || state.changed {
            return;
        }
        let now = self.ui_context.as_ref().map_or(0.0, |c| c.input(|i| i.time));
        if state.failed.is_some_and(|at| now - at < RETRY_SECS && now >= at) {
            return;
        }
        match self.services.save_projects(&self.session.projects, false) {
            Ok(()) => {
                self.session.projects.unsaved = false;
                if self.ui.home_view.projects.failed.take().is_some() {
                    self.toast(tr("Your folders and favorites are saved again"));
                }
            }
            Err(ProjectsNotSaved::Changed) => self.ui.home_view.projects.changed = true,
            Err(e) => {
                log::warn!("projects: couldn't save: {e:?}");
                let first = self.ui.home_view.projects.failed.replace(now).is_none();
                if first {
                    self.toast(trf("Couldn't save your folders and favorites: {error}", &[("error", &e.why())]));
                }
            }
        }
    }

    /// Another window saved the library: keep this window's over it (`keep_mine`), or take that
    /// one, giving up this window's changes.
    pub(crate) fn settle_changed(&mut self, keep_mine: bool) {
        self.ui.home_view.projects.changed = false;
        if keep_mine {
            match self.services.save_projects(&self.session.projects, true) {
                Ok(()) => self.session.projects.unsaved = false,
                Err(e) => self.toast(trf("Couldn't save your folders and favorites: {error}", &[("error", &e.why())])),
            }
            return;
        }
        match self.services.reload_projects() {
            Ok(mut theirs) => {
                theirs.kept = self.session.projects.kept;
                theirs.unsaved = false;
                self.session.projects = theirs;
                self.ui.home_view.projects.failed = None;
            }
            Err(e) => self.toast(trf("Couldn't read the folders and favorites another window saved: {error}", &[("error", &e)])),
        }
    }

    /// Before the last window closes: whether the library's changes are kept (saved now when they
    /// weren't yet). When they can't be, the person is asked first ([`quit_question`]).
    pub(crate) fn projects_kept_for_quit(&mut self) -> bool {
        if self.ui.home_view.projects.quit_anyway || !self.session.projects.unsaved {
            return true;
        }
        match self.services.save_projects(&self.session.projects, false) {
            Ok(()) => {
                self.session.projects.unsaved = false;
                true
            }
            Err(e) => {
                self.ui.home_view.projects.changed |= e == ProjectsNotSaved::Changed;
                self.ui.home_view.projects.quit_unsaved = Some(e.why());
                false
            }
        }
    }
}

/// The library's questions, while one is asked.
pub fn dialogs(app: &mut FigApp, ctx: &egui::Context) {
    changed_question(app, ctx);
    quit_question(app, ctx);
}

/// Another window saved the library since this one read it: keep this window's folders and
/// favorites (written over the other's), or use the other's (this window's changes are given up).
fn changed_question(app: &mut FigApp, ctx: &egui::Context) {
    if !app.ui.home_view.projects.changed {
        return;
    }
    let t = Tokens::get(ctx);
    let mut keep_mine = None;
    crate::dialogs::window(tr("Folders changed in another window"), ctx).id(Id::unique("home_projects_changed")).show(ctx, |ui| {
        ui.set_width(400.0);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        widgets::label(ui, tr("Another Kligma window saved your folders and favorites after this window read them."), t.text);
        widgets::label(
            ui,
            tr("Keep this window's, replacing the other window's changes, or use the other window's, giving up this window's."),
            t.text_secondary,
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if widgets::button(ui, tr("Keep this window's"), true, true).clicked() {
                keep_mine = Some(true);
            }
            if widgets::button(ui, tr("Use the other window's"), false, true).clicked() {
                keep_mine = Some(false);
            }
        });
    });
    if let Some(mine) = keep_mine {
        app.settle_changed(mine);
    }
}

/// The last window is closing and the library's changes couldn't be kept: stay, or quit without
/// them.
fn quit_question(app: &mut FigApp, ctx: &egui::Context) {
    let Some(why) = app.ui.home_view.projects.quit_unsaved.clone() else { return };
    let t = Tokens::get(ctx);
    let (mut open, mut stay, mut quit) = (true, false, false);
    crate::dialogs::window(tr("Folders not saved"), ctx).id(Id::unique("home_projects_quit")).order(egui::Order::Foreground).open(&mut open).show(
        ctx,
        |ui| {
            ui.set_width(400.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            widgets::label(ui, &trf("Your folders and favorites couldn't be saved: {error}", &[("error", &why)]), t.text);
            widgets::label(ui, tr("Quitting now loses the changes made to them since they were last saved."), t.text_secondary);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                stay = widgets::button(ui, tr("Cancel"), true, true).clicked();
                quit = widgets::button(ui, tr("Quit anyway"), false, true).clicked();
            });
        },
    );
    if quit {
        app.ui.home_view.projects.quit_unsaved = None;
        crate::windows::quit_now(app, ctx);
    } else if stay || !open {
        app.ui.home_view.projects.quit_unsaved = None;
    }
}

/// For `ui.inspect`: whether the library has changes to keep, and the questions asked about it.
pub fn inspect(app: &FigApp) -> Value {
    json!({
        "unsaved": app.session.projects.unsaved,
        "changedElsewhere": app.ui.home_view.projects.changed,
        "quitUnsaved": app.ui.home_view.projects.quit_unsaved,
    })
}
