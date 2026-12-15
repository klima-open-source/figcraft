//! Keeping the local project library, which the `projects.*` commands change (Kligma's home screen
//! shows the organization's projects instead): a save that fails, a library another window changed,
//! and a quit that can't keep the library.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Event, Modifiers, PointerButton, Pos2, Shape};
use figcraft_engine::Session;
use figcraft_engine::projects::Projects;
use serde_json::Value;

use crate::layers_drag_tests::Ui;
use crate::live_tests::{flat, texts};
use crate::{ProjectsNotSaved, Services};

#[derive(Default)]
struct Log {
    saved: Vec<Projects>,
    /// Saving fails while this is set.
    fail: bool,
    /// Another window saved this library: a save that doesn't overwrite it is refused.
    theirs: Option<Projects>,
}

struct Watch(Arc<Mutex<Log>>);
impl Services for Watch {
    fn save_projects(&mut self, projects: &Projects, overwrite: bool) -> Result<(), ProjectsNotSaved> {
        let mut log = self.0.lock().unwrap();
        if log.fail {
            return Err(ProjectsNotSaved::Failed("disk full".into()));
        }
        if log.theirs.is_some() && !overwrite {
            return Err(ProjectsNotSaved::Changed);
        }
        log.theirs = None;
        log.saved.push(projects.clone());
        Ok(())
    }
    fn reload_projects(&mut self) -> Result<Projects, String> {
        self.0.lock().unwrap().theirs.take().ok_or_else(|| "nothing saved".into())
    }
}

/// A library with one folder, kept between runs as the desktop app keeps it.
struct Lib {
    u: Ui,
    log: Arc<Mutex<Log>>,
}

fn lib() -> Lib {
    let mut s = Session::empty();
    s.prefs.getting_started_dismissed = true;
    s.projects.kept = true;
    s.projects.create_folder("NORTHWIND BUILDERS", 1).unwrap();
    s.projects.unsaved = false;
    let mut u = Ui::new(s);
    u.app.ui.home = true;
    let log = Arc::new(Mutex::new(Log::default()));
    u.app.services = Box::new(Watch(log.clone()));
    settle(&mut u);
    Lib { u, log }
}

fn projects(u: &Ui) -> Value {
    u.app.inspect()["homeProjects"].clone()
}

fn settle(u: &mut Ui) -> Vec<Shape> {
    for _ in 0..20 {
        u.frame(vec![]);
        std::thread::sleep(Duration::from_millis(2));
    }
    flat(&u.frame_output(vec![]).shapes)
}

fn click(u: &mut Ui, p: Pos2) {
    for pressed in [true, false] {
        u.frame(vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
    }
    u.frame(vec![]);
}

/// The middle of the last text `s` drawn (a dialog's button over its title).
fn last_center(s: &[Shape], text: &str) -> Pos2 {
    let (_, p, size) = texts(s).into_iter().rev().find(|(t, _, _)| t == text).unwrap_or_else(|| panic!("no text {text:?}"));
    p + size / 2.0
}

#[test]
fn a_failed_save_is_said_once_and_tried_again() {
    let mut l = lib();
    l.log.lock().unwrap().fail = true;
    l.u.app.run("projects.createFolder", serde_json::json!({"name": "HARBOR CONSTRUCTION"}));
    l.u.frame(vec![]);
    let toast = l.u.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
    assert!(toast.contains("Couldn't save your folders and favorites") && toast.contains("disk full"), "{toast}");
    assert!(l.u.app.session.projects.unsaved, "still to be kept");
    l.u.app.ui.toast = None;
    for _ in 0..10 {
        l.u.frame(vec![]);
    }
    assert!(l.u.app.ui.toast.is_none(), "said once, not every frame");
    l.log.lock().unwrap().fail = false;
    l.u.advance_clock(1000.0);
    l.u.frame(vec![]);
    assert!(!l.u.app.session.projects.unsaved);
    assert!(l.log.lock().unwrap().saved.last().is_some_and(|p| p.folders.iter().any(|f| f.name == "HARBOR CONSTRUCTION")));
    assert!(l.u.app.ui.toast.as_ref().is_some_and(|t| t.0 == "Your folders and favorites are saved again"));
}

#[test]
fn a_library_another_window_changed_is_asked_about_not_written_over() {
    for keep_mine in [false, true] {
        let mut l = lib();
        let mut theirs = l.u.app.session.projects.clone();
        theirs.create_folder("STUDIO NINE", 8).unwrap();
        theirs.kept = false;
        l.log.lock().unwrap().theirs = Some(theirs);
        l.u.app.run("projects.createFolder", serde_json::json!({"name": "HARBOR CONSTRUCTION"}));
        let s = settle(&mut l.u);
        assert_eq!(projects(&l.u)["changedElsewhere"], true);
        assert!(l.log.lock().unwrap().saved.is_empty(), "nothing written over theirs");
        click(&mut l.u, last_center(&s, if keep_mine { "Keep this window's" } else { "Use the other window's" }));
        settle(&mut l.u);
        let names: Vec<&str> = l.u.app.session.projects.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names.contains(&"HARBOR CONSTRUCTION"), keep_mine, "{names:?}");
        assert_eq!(names.contains(&"STUDIO NINE"), !keep_mine, "{names:?}");
        assert!(l.u.app.session.projects.kept, "still this app's library");
        assert!(!l.u.app.session.projects.unsaved);
        assert_eq!(projects(&l.u)["changedElsewhere"], false);
        assert_eq!(l.log.lock().unwrap().saved.len(), usize::from(keep_mine));
    }
}

#[test]
fn quitting_asks_when_the_library_cant_be_kept() {
    let mut l = lib();
    l.log.lock().unwrap().fail = true;
    l.u.app.run("projects.createFolder", serde_json::json!({"name": "HARBOR CONSTRUCTION"}));
    let ctx = l.u.ctx.clone();
    crate::windows::request_close(&mut l.u.app, &ctx);
    let s = settle(&mut l.u);
    assert!(!l.u.app.ui.quit, "the app stays open");
    assert!(projects(&l.u)["quitUnsaved"].as_str().is_some_and(|w| w.contains("disk full")));
    // Cancel: still open, nothing lost.
    click(&mut l.u, last_center(&s, "Cancel"));
    settle(&mut l.u);
    assert!(!l.u.app.ui.quit && l.u.app.session.projects.unsaved);
    // Asked again, and quit anyway.
    crate::windows::request_close(&mut l.u.app, &ctx);
    let s = settle(&mut l.u);
    click(&mut l.u, last_center(&s, "Quit anyway"));
    settle(&mut l.u);
    assert!(l.u.app.ui.quit);
}
