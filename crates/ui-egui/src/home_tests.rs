//! The home screen, drawn headless: the Templates grid (opened by click and by keyboard, searched,
//! filtered, its empty state, its names for screen readers, thumbnails cached per theme and no
//! frames once they are in), the first-run row (only without recent files) and the Getting
//! started card (closed, kept closed, and brought back from the Help menu).

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape};
use figcraft_engine::Session;
use figcraft_engine::online::OnlineFile;
use figcraft_engine::templates::TEMPLATES;
use serde_json::{Value, json};

use crate::home::{Section, cached_thumbnails};
use crate::layers_drag_tests::Ui;
use crate::live_tests::{flat, has_text, text_center, texts};

/// The app as a first run finds it: no documents, no recent files.
fn first_run() -> Ui {
    Ui::new(Session::empty())
}

fn shapes(u: &mut Ui) -> Vec<Shape> {
    flat(&u.frame_output(vec![]).shapes)
}

/// Enough frames for every thumbnail in view (they render one a frame) and what follows a click,
/// then until every recent file has been looked at: the reader is a thread of its own, and until it
/// answers a file's card is a skeleton without its name (on a loaded machine, 12 frames weren't
/// always enough, #351).
fn settle(u: &mut Ui) -> Vec<Shape> {
    for _ in 0..12 {
        u.frame(vec![]);
    }
    for _ in 0..400 {
        let files = u.app.inspect()["homeRecents"]["files"].as_array().cloned().unwrap_or_default();
        if files.iter().all(|f| !f["exists"].is_null()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        u.frame(vec![]);
    }
    shapes(u)
}

fn click(u: &mut Ui, p: Pos2) {
    for pressed in [true, false] {
        u.frame(vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
    }
    u.frame(vec![]);
}

fn press(u: &mut Ui, key: Key) {
    for pressed in [true, false] {
        u.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }]);
    }
}

fn templates_tab(u: &mut Ui) -> Vec<Shape> {
    let s = shapes(u);
    click(u, text_center(&s, "Templates"));
    assert_eq!(u.app.ui.home_view.section, Section::Templates);
    settle(u)
}

#[test]
fn the_sidebar_has_recents_online_and_templates_and_no_placeholders() {
    let mut u = first_run();
    let s = shapes(&mut u);
    assert!(has_text(&s, "Recents") && has_text(&s, "Online") && has_text(&s, "Templates"));
    assert!(!has_text(&s, "Drafts") && !has_text(&s, "Community"));
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    let nodes: Vec<_> = u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect();
    let tab = |label: &str| nodes.iter().find(|n| n.role() == Role::Tab && n.label() == Some(label)).unwrap_or_else(|| panic!("no tab {label}"));
    assert_eq!((tab("Recents").is_selected(), tab("Online").is_selected(), tab("Templates").is_selected()), (Some(true), Some(false), Some(false)));
    // In reading order: Recents, Online, Templates.
    let top = |label: &str| tab(label).bounds().unwrap().y0;
    assert!(top("Recents") < top("Online") && top("Online") < top("Templates"));
    // Each is clicked into, and `ui.inspect` and `ui.set {homeSection}` name them the same way.
    for (label, section) in [("Online", Section::Online), ("Templates", Section::Templates), ("Recents", Section::Recents)] {
        let s = shapes(&mut u);
        click(&mut u, text_center(&s, label));
        assert_eq!(u.app.ui.home_view.section, section);
        let inspect = u.app.inspect();
        assert_eq!(inspect["homeSection"], section.id());
        assert_eq!(inspect["online"]["open"], section == Section::Online);
        assert_eq!(Section::parse(section.id()), Some(section));
    }
    assert_eq!(Section::parse("drafts"), None);
    // The Online section is the online files' own.
    u.app.ui.home_view.section = Section::Online;
    let s = settle(&mut u);
    assert!(has_text(&s, "Online files") && !has_text(&s, "Getting started") && !has_text(&s, "Start from a template"));
}

#[test]
fn the_templates_grid_shows_every_template_and_a_click_opens_a_new_document() {
    let mut u = first_run();
    let s = templates_tab(&mut u);
    for t in TEMPLATES {
        assert!(has_text(&s, t.name), "{}", t.name);
    }
    assert!(has_text(&s, "Apps · 390 × 844"), "the kind and size tag");
    assert_eq!(cached_thumbnails(&u.ctx, false).len(), TEMPLATES.len(), "every card has its picture");
    click(&mut u, text_center(&s, "Dashboard"));
    assert_eq!(u.app.session.docs.len(), 1);
    let ds = u.app.session.ds().unwrap();
    assert_eq!(ds.doc.name, "Dashboard");
    assert!(ds.path.is_none() && !ds.is_dirty(), "a new, untitled-on-disk document");
    assert!(!u.app.ui.home, "and the editor shows it");
    // Again: another document, the first untouched.
    let before = u.app.session.docs[0].doc.clone();
    u.app.ui.home = true;
    let s = settle(&mut u);
    // (Its tag: the name is also on the open document's tab now.)
    click(&mut u, text_center(&s, "Apps · 1440 × 960"));
    assert_eq!(u.app.session.docs.len(), 2);
    assert!(std::sync::Arc::ptr_eq(&u.app.session.docs[0].doc, &before));
}

#[test]
fn cards_are_reached_with_tab_named_for_screen_readers_and_opened_with_enter() {
    let mut u = first_run();
    templates_tab(&mut u);
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    let nodes: Vec<_> = u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect();
    for t in TEMPLATES {
        let name = format!("{}: {}", t.name, t.description);
        assert!(nodes.iter().any(|n| n.role() == Role::Button && n.label() == Some(name.as_str())), "no button named {name:?}");
    }
    assert!(nodes.iter().any(|n| n.label() == Some("Search templates")));
    // Tab walks the controls; the first card it reaches opens with Enter.
    let mut reached = false;
    for _ in 0..40 {
        press(&mut u, Key::Tab);
        if crate::a11y::focused_name(&u.ctx).starts_with("Mobile app: ") {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab never reached the first card");
    press(&mut u, Key::Enter);
    u.frame(vec![]);
    assert_eq!(u.app.session.doc().unwrap().name, "Mobile app");
    assert!(!u.app.ui.home);
}

#[test]
fn search_and_kind_filter_the_grid_and_nothing_found_offers_a_way_back() {
    let mut u = first_run();
    templates_tab(&mut u);
    u.app.ui.home_view.query = "icon".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "Icon set starter") && !has_text(&s, "Dashboard"));
    // Descriptions and kinds match too, whatever the case.
    u.app.ui.home_view.query = "  PROTOTYPE ".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "Mobile app") && !has_text(&s, "Landing page"));
    u.app.ui.home_view.query.clear();
    let s = settle(&mut u);
    click(&mut u, text_center(&s, "Websites"));
    let s = settle(&mut u);
    assert!(has_text(&s, "Landing page") && !has_text(&s, "Mobile app") && !has_text(&s, "Icon set starter"));
    u.app.ui.home_view.query = "zzz".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "No templates match your search"));
    assert!(TEMPLATES.iter().all(|t| !has_text(&s, t.name)));
    click(&mut u, text_center(&s, "Show all templates"));
    let s = settle(&mut u);
    assert!(u.app.ui.home_view.query.is_empty() && u.app.ui.home_view.kind.is_none());
    assert!(TEMPLATES.iter().all(|t| has_text(&s, t.name)));
}

#[test]
fn typing_in_the_search_field_filters() {
    let mut u = first_run();
    let s = templates_tab(&mut u);
    let field = text_center(&s, "Search templates");
    click(&mut u, field);
    u.frame(vec![Event::Text("slides".into())]);
    let s = settle(&mut u);
    assert_eq!(u.app.ui.home_view.query, "slides");
    assert!(has_text(&s, "Presentation slides") && !has_text(&s, "Dashboard"));
    assert!(u.app.session.docs.is_empty(), "typing opens nothing");
}

#[test]
fn home_search_finds_known_files_and_opens_an_existing_tab() {
    let mut session = Session::new();
    session.execute("file.rename", &json!({"name": "North Trail"})).unwrap();
    session.docs[0].path = Some("C:/designs/North Trail.figcraft".into());
    session.prefs.recent_files =
        vec!["C:/designs/North Trail.figcraft".into(), "C:/designs/South Trail.figcraft".into(), "C:/designs/Other.figcraft".into()];
    session.prefs.online_files.push(OnlineFile {
        server: "wss://share.example/".into(),
        file: "trail".into(),
        name: "Trail Live".into(),
        owner: "test-only-secret".into(),
        ..OnlineFile::default()
    });
    let mut u = Ui::new(session);
    u.app.ui.home = true;
    u.app.ui.home_view.file_query = "  TRAIL  ".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "Search results"));
    assert!(has_text(&s, "North Trail") && has_text(&s, "South Trail") && has_text(&s, "Trail Live"));
    assert!(!has_text(&s, "Other") && !has_text(&s, "test-only-secret"));
    assert_eq!(texts(&s).iter().filter(|(name, pos, _)| name == "North Trail" && pos.y > 90.0).count(), 1, "an open file is not repeated in recents");
    assert_eq!(u.app.inspect()["homeSearch"], "  TRAIL  ");

    u.app.ui.home_view.file_query = "nothing matches".into();
    let s = shapes(&mut u);
    assert!(has_text(&s, "No files or templates match your search"));
    assert!(!has_text(&s, "Trail Live") && !has_text(&s, "South Trail"));
    assert!(!texts(&s).iter().any(|(name, pos, _)| name == "North Trail" && pos.y > 90.0));

    u.app.ui.home_view.file_query = "north".into();
    let s = shapes(&mut u);
    click(&mut u, text_center(&s, "North Trail"));
    assert!(!u.app.ui.home, "choosing an open result shows its editor tab");
    assert_eq!(u.app.session.docs.len(), 1);
}

#[test]
fn home_search_shows_a_saved_files_preview() {
    let dir = std::env::temp_dir().join(format!("figcraft-home-search-preview-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Search preview.figcraft");
    let image = image::RgbaImage::from_pixel(64, 32, image::Rgba([30, 140, 210, 255]));
    let mut png = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let doc = figcraft_doc::Document::new("Search preview");
    std::fs::write(&path, figcraft_format::save_bytes(&doc, Some(&png)).unwrap()).unwrap();

    let mut session = Session::empty();
    session.prefs.recent_files.push(path.to_string_lossy().into_owned());
    let mut u = Ui::new(session);
    u.app.ui.home_view.file_query = "Search preview".into();
    for _ in 0..400 {
        u.frame(vec![]);
        if u.app.inspect()["homeRecents"]["files"][0]["picture"] == "picture" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let s = shapes(&mut u);
    assert!(has_text(&s, "Search preview"));
    assert!(s.iter().any(|s| matches!(s, Shape::Mesh(m) if m.texture_id != egui::TextureId::default())), "the saved preview is drawn");
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir(dir);
}

#[test]
fn home_search_field_filters_as_typed_and_a_section_click_clears_it() {
    let mut u = first_run();
    u.app.session.prefs.recent_files = vec!["C:/designs/Glacier.figcraft".into(), "C:/designs/Forest.figcraft".into()];
    let s = shapes(&mut u);
    click(&mut u, text_center(&s, "Search files and templates"));
    u.frame(vec![Event::Text("glacier".into())]);
    let s = settle(&mut u);
    assert_eq!(u.app.ui.home_view.file_query, "glacier");
    assert!(has_text(&s, "Glacier") && !has_text(&s, "Forest"));
    click(&mut u, text_center(&s, "Recents"));
    assert!(u.app.ui.home_view.file_query.is_empty());
    let s = shapes(&mut u);
    assert!(has_text(&s, "Forest"));
    // Escape in the field clears the search too.
    click(&mut u, text_center(&s, "Search files and templates"));
    u.frame(vec![Event::Text("forest".into())]);
    assert_eq!(u.app.ui.home_view.file_query, "forest");
    u.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    assert!(u.app.ui.home_view.file_query.is_empty(), "Escape clears the search");
}

/// A search keeps what the recent files it doesn't match know: back from it, their pictures and
/// the selection are still there (nothing is read again).
#[test]
fn a_search_keeps_the_other_recent_files_pictures_and_the_selection() {
    let dir = std::env::temp_dir().join(format!("figcraft-home-search-cache-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([30, 140, 210, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let paths: Vec<String> = ["Alpine", "Basin"]
        .into_iter()
        .map(|name| {
            let path = dir.join(format!("{name}.figcraft"));
            std::fs::write(&path, figcraft_format::save_bytes(&figcraft_doc::Document::new(name), Some(&png)).unwrap()).unwrap();
            path.to_string_lossy().into_owned()
        })
        .collect();
    let mut session = Session::empty();
    session.prefs.recent_files = paths.clone();
    let mut u = Ui::new(session);
    let pictures = |u: &mut Ui| -> Vec<serde_json::Value> {
        u.app.inspect()["homeRecents"]["files"].as_array().unwrap().iter().map(|f| f["picture"].clone()).collect()
    };
    for _ in 0..400 {
        u.frame(vec![]);
        if pictures(&mut u).iter().all(|p| p == "picture") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(pictures(&mut u).iter().all(|p| p == "picture"), "both pictures are in");
    u.app.ui.home_view.recents.selected = Some(paths[1].clone());
    u.app.ui.home_view.file_query = "alpine".into();
    let s = shapes(&mut u);
    assert!(has_text(&s, "Alpine") && !has_text(&s, "Basin"));
    u.app.ui.home_view.file_query.clear();
    u.frame(vec![]);
    assert!(pictures(&mut u).iter().all(|p| p == "picture"), "no picture is read again");
    assert_eq!(u.app.ui.home_view.recents.selected.as_deref(), Some(paths[1].as_str()), "the selection stays");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn home_search_includes_templates_and_opens_a_matching_card() {
    let mut u = first_run();
    u.app.ui.home_view.file_query = "MOBILE".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "Templates") && has_text(&s, "Mobile app"));
    assert!(!has_text(&s, "Dashboard"));
    click(&mut u, text_center(&s, "Mobile app"));
    assert_eq!(u.app.session.doc().unwrap().name, "Mobile app");
    assert!(!u.app.ui.home);
}

#[test]
fn empty_home_search_can_browse_all_templates() {
    let mut u = first_run();
    u.app.ui.home_view.file_query = "no such design".into();
    let s = shapes(&mut u);
    assert!(has_text(&s, "No files or templates match your search"));
    click(&mut u, text_center(&s, "Show all templates"));
    assert!(u.app.ui.home_view.file_query.is_empty());
    assert_eq!(u.app.ui.home_view.section, Section::Templates);
    assert!(has_text(&settle(&mut u), "Dashboard"));
}

#[test]
fn thumbnails_are_cached_per_theme() {
    let mut u = first_run();
    templates_tab(&mut u);
    assert_eq!(cached_thumbnails(&u.ctx, false).len(), TEMPLATES.len());
    assert!(cached_thumbnails(&u.ctx, true).is_empty());
    u.app.session.prefs.theme = "dark".into();
    settle(&mut u);
    assert_eq!(cached_thumbnails(&u.ctx, true).len(), TEMPLATES.len(), "the dark theme's pictures");
    assert_eq!(cached_thumbnails(&u.ctx, false).len(), TEMPLATES.len(), "the light ones are kept");
}

#[test]
fn the_home_screen_draws_no_frames_once_its_thumbnails_are_in() {
    let (mut h, _) = crate::live_tests::Harness::new();
    h.app.ui.home = true;
    for tab in [Section::Templates, Section::Online, Section::Recents] {
        h.app.ui.home_view.section = tab;
        h.frames(60);
        let (_, delay) = h.frame(vec![]);
        assert!(delay >= std::time::Duration::from_secs(1), "{tab:?} asks for a frame in {delay:?}: {:?}", h.ctx.repaint_causes());
    }
    assert_eq!(cached_thumbnails(&h.ctx, false).len(), TEMPLATES.len());
}

#[test]
fn a_first_run_offers_templates_on_recents_and_recent_files_replace_them() {
    let mut u = first_run();
    let s = settle(&mut u);
    assert!(has_text(&s, "Start from a template"));
    let offered = TEMPLATES.iter().filter(|t| has_text(&s, t.name)).count();
    assert_eq!(offered, 4);
    assert!(!has_text(&s, "Recent files") && !has_text(&s, "Open files"));
    click(&mut u, text_center(&s, "See all templates"));
    assert_eq!(u.app.ui.home_view.section, Section::Templates);
    // From the row: a click opens it.
    u.app.ui.home_view.section = Section::Recents;
    let s = settle(&mut u);
    click(&mut u, text_center(&s, "Landing page"));
    assert_eq!(u.app.session.doc().unwrap().name, "Landing page");
    // With a recent file, the list shows in the row's place.
    u.app.ui.home = true;
    u.app.session.prefs.recent_files = vec!["/tmp/ridgeline.figcraft".into()];
    let s = settle(&mut u);
    assert!(has_text(&s, "Recent files") && has_text(&s, "ridgeline"));
    assert!(!has_text(&s, "Start from a template") && !has_text(&s, "See all templates"));
    assert!(has_text(&s, "Open files"), "the document opened from the template is listed");
}

#[test]
fn an_open_files_long_name_and_path_share_their_row_without_overlapping() {
    let name = "Quarterly planning: onboarding flow review with annotations and handoff notes";
    let long = "/Users/alex/Documents/Clients/Northwind Traders/2026 Website relaunch/Design reviews/Week 42/onboarding-flow-review.figcraft";
    let short = "/tmp/wireframes.figcraft";
    let mut s = Session::new();
    s.execute("file.rename", &json!({"name": name})).unwrap();
    s.docs[0].path = Some(long.into());
    s.execute("file.new", &json!({"name": "Wireframes"})).unwrap();
    s.docs[1].path = Some(short.into());
    let mut u = Ui::new(s);
    u.app.ui.home = true;
    u.app.session.prefs.getting_started_dismissed = true;
    let s = settle(&mut u);
    assert!(has_text(&s, "Open files"));
    // A row that fits shows its name and path in full.
    assert!(has_text(&s, "Wireframes") && has_text(&s, short));
    // One that doesn't: the name, then the end of its path, side by side.
    let all = texts(&s);
    let rect = |(_, p, size): &(String, Pos2, egui::Vec2)| Rect::from_min_size(*p, *size);
    let detail = all.iter().find(|(t, _, _)| t.ends_with("/onboarding-flow-review.figcraft")).expect("the path");
    let detail_rect = rect(detail);
    let shown_name =
        all.iter().find(|e| e.0.starts_with('Q') && (rect(e).center().y - detail_rect.center().y).abs() < 2.0).expect("the name on the path's row");
    let name_rect = rect(shown_name);
    assert!(shown_name.0.starts_with("Quarterly planning: onboarding") && shown_name.0.ends_with('…'), "{:?}", shown_name.0);
    assert!(name_rect.max.x + 12.0 <= detail_rect.min.x, "{:?} {name_rect:?} overlaps {:?} {detail_rect:?}", shown_name.0, detail.0);
    assert!(detail.0.starts_with('…') && long.ends_with(detail.0.trim_start_matches('…')), "{:?}", detail.0);
    // Hovered, the row shows them in full.
    u.frame(vec![Event::PointerMoved(name_rect.center())]);
    for _ in 0..60 {
        u.frame(vec![]);
    }
    assert!(texts(&shapes(&mut u)).iter().any(|(t, _, _)| t.contains(long)), "no tooltip with the full path");
}

#[test]
fn the_getting_started_card_closes_stays_closed_and_comes_back_from_help() {
    let mut u = first_run();
    let s = settle(&mut u);
    assert!(has_text(&s, "Getting started"));
    for tip in ["Draw a frame", "Add auto layout", "Make a component", "Prototype", "Share with a code", "Export"] {
        assert!(has_text(&s, tip), "{tip}");
    }
    // Shortcuts come from the keymap.
    let key = crate::home::shortcut("layout.add").unwrap();
    assert!(has_text(&s, &key), "the auto layout shortcut {key:?}");
    // The close button is named, and closes the card.
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    let nodes = u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes;
    let close = nodes.iter().map(|(_, n)| n).find(|n| n.label().is_some_and(|l| l.starts_with("Hide these tips"))).expect("a named close button");
    let b = close.bounds().unwrap();
    click(&mut u, Pos2::new(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32));
    assert!(u.app.session.prefs.getting_started_dismissed);
    let s = settle(&mut u);
    assert!(!has_text(&s, "Getting started") && !has_text(&s, "Draw a frame"));
    assert!(has_text(&s, "Start from a template"), "the rest of the screen stays");
    // The preference is kept with the others, so it stays closed next time.
    let kept: figcraft_engine::Prefs = serde_json::from_value(serde_json::to_value(&u.app.session.prefs).unwrap()).unwrap();
    assert!(kept.getting_started_dismissed);
    // Help ▸ Getting started: back on the home screen, from wherever.
    u.app.run("file.new", json!({}));
    u.app.ui.home = false;
    u.app.ui.home_view.section = Section::Templates;
    crate::menus::invoke(&mut u.app, "help.gettingStarted");
    assert!(u.app.ui.home && u.app.ui.home_view.section == Section::Recents && !u.app.session.prefs.getting_started_dismissed);
    assert!(has_text(&settle(&mut u), "Getting started"));
}

#[test]
fn the_file_menu_item_shows_the_templates() {
    let mut u = Ui::new(Session::new());
    u.app.ui.home = false;
    crate::menus::invoke(&mut u.app, "file.newFromTemplate");
    assert!(u.app.ui.home && u.app.ui.home_view.section == Section::Templates);
    assert_eq!(u.app.session.docs.len(), 1, "nothing opens until one is chosen");
    assert!(has_text(&settle(&mut u), "Wireframe kit"));
}

#[test]
fn tab_walks_the_sidebar_in_order_before_a_sections_controls() {
    let mut u = first_run();
    let mut names = Vec::new();
    for _ in 0..40 {
        press(&mut u, Key::Tab);
        let name = crate::a11y::focused_name(&u.ctx);
        if !name.is_empty() && names.last() != Some(&name) {
            names.push(name);
        }
    }
    let at = |name: &str| names.iter().position(|n| n == name).unwrap_or_else(|| panic!("Tab never reached {name:?}: {names:?}"));
    assert!(at("Recents") < at("Online") && at("Online") < at("Templates") && at("Templates") < at("Open file"), "{names:?}");
}

/// A temporary directory of its own for a test's files, removed with them when dropped.
struct Temp(std::path::PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("figcraft-home-drop-{}-{stamp}-{n}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Ok(files) = std::fs::read_dir(&self.0) {
            for file in files.flatten() {
                let _ = std::fs::remove_file(file.path());
            }
        }
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// A file dropped on the window, as the windowing backend hands it over (read from its path).
#[derive(Debug)]
struct Dropped(std::path::PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// Drag `path` over the window (one frame: what it shows), then drop it (one frame).
fn drop_file(u: &mut Ui, path: &std::path::Path) -> Vec<Shape> {
    let hovered = egui::HoveredFile { path: Some(path.to_path_buf()), mime: String::new() };
    let hovering = flat(&u.frame_raw(egui::RawInput { hovered_files: vec![hovered], ..Default::default() }).shapes);
    let file: egui::DroppedFileHandle = std::sync::Arc::new(Dropped(path.to_path_buf()));
    u.frame_raw(egui::RawInput { dropped_files: vec![file], ..Default::default() });
    hovering
}

/// A file dropped with its contents but no file on disk (a virtual file from another app).
#[derive(Debug)]
struct DroppedBytes(std::path::PathBuf, Vec<u8>);

impl egui::DroppedFile for DroppedBytes {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(self.1.clone())
    }
}

#[test]
fn dropping_a_file_without_one_on_disk_opens_it_as_a_new_unsaved_document() {
    let dir = Temp::new();
    let path = dir.path("virtual.svg");
    assert!(!path.exists());
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#.to_vec();
    let mut u = first_run();
    u.app.ui.home = true;
    let file: egui::DroppedFileHandle = std::sync::Arc::new(DroppedBytes(path.clone(), svg));
    u.frame_raw(egui::RawInput { dropped_files: vec![file], ..Default::default() });
    assert_eq!(u.app.ui.pending_opens.len(), 1);
    for _ in 0..3 {
        u.frame(vec![]);
    }
    assert!(u.app.ui.pending_opens.is_empty());
    assert_eq!(u.app.ui.last_error, None);
    assert_eq!(u.app.session.docs.len(), 1, "the dropped contents open");
    assert_eq!(u.app.session.docs[0].path, None, "with no save path made up for them");
    assert!(u.app.session.docs[0].doc.nodes().any(|n| matches!(n.kind, figcraft_doc::NodeKind::Rectangle)), "the SVG's content");
    assert!(!u.app.ui.home, "and the editor shows it");
    assert!(!path.exists(), "nothing is written");
}

/// What a drop's read gives, once it has arrived.
type Arrival = std::rc::Rc<std::cell::RefCell<Option<Result<Vec<u8>, String>>>>;

/// A drop whose contents arrive later, as every drop in the browser does: pending until `arrived`
/// holds them.
fn later(arrived: &Arrival) -> crate::ReadFuture {
    let arrived = arrived.clone();
    Box::pin(std::future::poll_fn(move |_| match arrived.borrow_mut().take() {
        Some(bytes) => std::task::Poll::Ready(bytes),
        None => std::task::Poll::Pending,
    }))
}

#[test]
fn a_dropped_file_whose_contents_arrive_later_opens_once_they_do() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#.to_vec();
    let arrived = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mut u = first_run();
    u.app.ui.home = true;
    u.app.ui.pending_opens.push(crate::pending_open::PendingOpen {
        label: "Browser drop.svg".into(),
        params: json!({"name": "Browser drop.svg"}),
        command: "file.open",
        target: None,
        read: Some(later(&arrived)),
        opened: None,
    });
    // egui lays a new card out invisibly on its first frame.
    u.frame(vec![]);
    for _ in 0..5 {
        let s = flat(&u.frame_output(vec![]).shapes);
        assert!(has_text(&s, "Browser drop.svg"), "the card shows while the contents are read");
    }
    assert!(u.app.session.docs.is_empty(), "nothing opens before the contents arrive");
    *arrived.borrow_mut() = Some(Ok(svg));
    for _ in 0..3 {
        u.frame(vec![]);
    }
    assert!(u.app.ui.pending_opens.is_empty());
    assert_eq!(u.app.ui.last_error, None);
    assert_eq!(u.app.session.docs.len(), 1, "the contents open");
    assert_eq!(u.app.session.docs[0].path, None);
    assert!(u.app.session.docs[0].doc.nodes().any(|n| matches!(n.kind, figcraft_doc::NodeKind::Rectangle)), "the SVG's content");
    assert!(!u.app.ui.home);
}

#[test]
fn a_dropped_file_that_cannot_be_read_says_so_and_opens_nothing() {
    let arrived = std::rc::Rc::new(std::cell::RefCell::new(Some(Err(crate::unreadable("Unreadable.figcraft")))));
    let mut u = first_run();
    u.app.ui.home = true;
    u.app.ui.pending_opens.push(crate::pending_open::PendingOpen {
        label: "Unreadable.figcraft".into(),
        params: json!({"name": "Unreadable.figcraft"}),
        command: "file.open",
        target: None,
        read: Some(later(&arrived)),
        opened: None,
    });
    for _ in 0..3 {
        u.frame(vec![]);
    }
    assert!(u.app.ui.pending_opens.is_empty());
    assert!(u.app.session.docs.is_empty());
    assert_eq!(u.app.ui.last_error.as_deref(), Some("Couldn't read Unreadable.figcraft."));
}

#[test]
fn dropping_a_native_file_on_the_home_screen_opens_it() {
    let dir = Temp::new();
    let path = dir.path("Dropped.figcraft");
    let mut saved = Session::new();
    saved.execute("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    assert!(path.exists());
    let mut u = first_run();
    u.app.ui.home = true;
    let s = drop_file(&mut u, &path);
    assert!(has_text(&s, "Drop to open"), "dragging over the home screen says what a drop does");
    // The file waits behind its card, which is on screen before it opens.
    assert_eq!(u.app.ui.pending_opens.len(), 1);
    assert!(u.app.session.docs.is_empty(), "nothing opens in the frame of the drop");
    let s = flat(&u.frame_output(vec![]).shapes);
    assert!(has_text(&s, "Opening as a new file") && has_text(&s, "Opening the file…") && has_text(&s, "Dropped.figcraft"), "the card shows");
    assert_eq!(u.app.ui.pending_opens.len(), 1);
    assert!(u.app.session.docs.is_empty(), "the card is drawn first");
    assert_eq!(u.app.inspect()["pendingOpens"], 1);
    u.frame(vec![]);
    assert!(u.app.ui.pending_opens.is_empty());
    assert_eq!(u.app.session.docs.len(), 1);
    assert_eq!(u.app.session.docs[0].path.as_deref(), Some(path.to_string_lossy().as_ref()));
    assert!(!u.app.ui.home, "and the editor shows it");
    assert!(u.app.ui.toast.as_ref().is_none_or(|t| !t.0.starts_with("Drop a")), "no turning away");
}

#[test]
fn dropping_a_native_file_on_canvas_keeps_its_receiving_document_after_tab_switch() {
    let dir = Temp::new();
    let path = dir.path("Canvas import.svg");
    std::fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#).unwrap();

    let mut session = Session::new();
    let target_uid = session.ds().unwrap().uid;
    let target_page = session.page().unwrap();
    let target_name = session.doc().unwrap().name.clone();
    session.execute("file.new", &json!({"name": "Other tab"})).unwrap();
    let other_uid = session.ds().unwrap().uid;
    session.active = 0;
    let mut u = Ui::new(session);
    u.app.ui.home = false;
    u.frame(vec![]);
    let pos = u.app.canvas.rect.center();
    let file: egui::DroppedFileHandle = std::sync::Arc::new(Dropped(path.clone()));
    u.frame_raw(egui::RawInput { events: vec![Event::PointerMoved(pos)], dropped_files: vec![file], ..Default::default() });
    let pending = u.app.ui.pending_opens.first().unwrap();
    assert_eq!(pending.target.as_ref().map(|target| (target.uid, target.page)), Some((target_uid, target_page)));
    assert_eq!(pending.target.as_ref().map(|target| target.name.as_str()), Some(target_name.as_str()));

    u.frame(vec![]);
    u.app.session.active = 1;
    assert_eq!(u.app.session.ds().unwrap().uid, other_uid, "the UI switched tabs while the card was displayed");
    assert_eq!(u.app.ui.pending_opens.len(), 1, "the switch happens before dispatch");
    u.frame(vec![]);

    assert_eq!(u.app.session.ds().unwrap().uid, other_uid, "the user's active tab stays in front");
    let layers = |uid: u64| {
        let doc = &u.app.session.docs.iter().find(|doc| doc.uid == uid).unwrap().doc;
        doc.node(doc.pages[0]).unwrap().children.len()
    };
    assert_eq!((layers(target_uid), layers(other_uid)), (1, 0), "the drop lands in the tab that received it");
}

#[test]
fn dropping_a_document_on_canvas_opens_it_as_a_new_file() {
    let dir = Temp::new();
    let path = dir.path("Dropped.figcraft");
    let mut saved = Session::new();
    saved.execute("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    let mut u = Ui::new(Session::new());
    u.app.ui.home = false;
    u.frame(vec![]);
    let before = u.app.session.doc().unwrap().clone();
    let s = drop_file(&mut u, &path);
    assert!(has_text(&s, "Drop to open"), "dragging a document over the canvas says it opens");
    let s = flat(&u.frame_output(vec![]).shapes);
    assert!(has_text(&s, "Opening as a new file"), "the card says so too");
    u.frame(vec![]);
    assert!(u.app.ui.pending_opens.is_empty());
    assert_eq!(u.app.session.docs.len(), 2, "a tab of its own");
    assert_eq!(u.app.session.ds().unwrap().path.as_deref(), Some(path.to_string_lossy().as_ref()), "in front");
    assert_eq!(u.app.session.docs[0].doc.as_ref(), &before, "the file that was open gets no pages added");
}

#[test]
fn a_document_dropped_on_canvas_without_a_file_on_disk_opens_as_a_new_file() {
    // Every drop in the browser (#916).
    let dir = Temp::new();
    let saved = dir.path("Saved.figcraft");
    Session::new().execute("file.saveAs", &json!({"path": saved.to_string_lossy()})).unwrap();
    let bytes = std::fs::read(&saved).unwrap();
    let mut u = Ui::new(Session::new());
    u.app.ui.home = false;
    u.frame(vec![]);
    let pos = u.app.canvas.rect.center();
    let file: egui::DroppedFileHandle = std::sync::Arc::new(DroppedBytes("Shared.figcraft".into(), bytes));
    u.frame_raw(egui::RawInput { events: vec![Event::PointerMoved(pos)], dropped_files: vec![file], ..Default::default() });
    for _ in 0..3 {
        u.frame(vec![]);
    }
    assert!(u.app.ui.pending_opens.is_empty());
    assert_eq!(u.app.ui.last_error, None);
    assert_eq!(u.app.session.docs.len(), 2, "a tab of its own");
    assert_eq!(u.app.session.docs[0].doc.pages.len(), 1, "no pages added to the open file");
    assert_eq!(u.app.session.docs[1].path, None, "with no save path made up for it");
}

#[test]
fn dropping_several_files_on_canvas_places_them_side_by_side() {
    let dir = Temp::new();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#f00"/></svg>"##;
    let paths: Vec<_> = ["a.svg", "b.svg", "c.svg"].iter().map(|n| dir.path(n)).collect();
    for path in &paths {
        std::fs::write(path, svg).unwrap();
    }
    let mut u = Ui::new(Session::new());
    u.app.ui.home = false;
    u.frame(vec![]);
    let pos = u.app.canvas.rect.center();
    let files: Vec<egui::DroppedFileHandle> = paths.iter().map(|p| std::sync::Arc::new(Dropped(p.clone())) as egui::DroppedFileHandle).collect();
    u.frame_raw(egui::RawInput { events: vec![Event::PointerMoved(pos)], dropped_files: files, ..Default::default() });
    for _ in 0..4 {
        u.frame(vec![]);
    }
    assert!(u.app.ui.pending_opens.is_empty());
    let doc = u.app.session.doc().unwrap();
    let page = u.app.session.page().unwrap();
    let rects: Vec<_> = doc.node(page).unwrap().children.iter().map(|c| doc.world_bounds(*c).unwrap()).collect();
    assert_eq!(rects.len(), 3);
    for pair in rects.windows(2) {
        assert!(pair[1].x0 > pair[0].x1, "left to right with a gap: {rects:?}");
    }
}

#[test]
fn canvas_import_uses_queued_page_and_restores_the_page_selected_while_waiting() {
    let dir = Temp::new();
    let path = dir.path("Queued.svg");
    std::fs::write(&path, r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#f00"/></svg>"##)
        .unwrap();

    let mut session = Session::new();
    let target_uid = session.ds().unwrap().uid;
    let first_page = session.page().unwrap();
    session.execute("page.add", &json!({"name": "Second page"})).unwrap();
    let second_page = session.page().unwrap();
    let second_page_shape = session.execute("node.create", &json!({"type": "rectangle", "x": 30, "y": 40, "width": 12, "height": 14})).unwrap()["id"]
        .as_u64()
        .map(figcraft_doc::NodeId)
        .unwrap();
    session.execute("page.select", &json!({"id": first_page})).unwrap();
    session.execute("file.new", &json!({"name": "Other tab"})).unwrap();
    let other_uid = session.ds().unwrap().uid;
    session.active = 0;
    let mut u = Ui::new(session);
    u.app.ui.home = false;
    u.frame(vec![]);
    let pos = u.app.canvas.rect.center();
    let file: egui::DroppedFileHandle = std::sync::Arc::new(Dropped(path));
    u.frame_raw(egui::RawInput { events: vec![Event::PointerMoved(pos)], dropped_files: vec![file], ..Default::default() });
    let queued_params = u.app.ui.pending_opens[0].params.clone();
    assert_eq!(u.app.ui.pending_opens[0].target.as_ref().map(|target| (target.uid, target.page)), Some((target_uid, first_page)));

    u.frame(vec![]);
    u.app.session.execute("page.select", &json!({"id": second_page})).unwrap();
    u.app.session.execute("select.set", &json!({"ids": [second_page_shape]})).unwrap();
    u.app.session.active = 1;
    u.frame(vec![]);
    let target_index = u.app.session.docs.iter().position(|doc| doc.uid == target_uid).unwrap();
    let imported = u.app.session.docs[target_index].doc.node(first_page).unwrap().children[0];
    let doc = &u.app.session.docs[target_index].doc;
    assert_eq!(doc.page_of(imported), Some(first_page));
    let bounds = doc.world_bounds(imported).unwrap();
    assert!((bounds.x0 - queued_params["x"].as_f64().unwrap()).abs() < 1.0);
    assert!((bounds.y0 - queued_params["y"].as_f64().unwrap()).abs() < 1.0);
    assert_eq!(doc.node(second_page).unwrap().children, [second_page_shape]);
    assert_eq!(u.app.session.ds().unwrap().uid, other_uid);
    assert_eq!(u.app.session.docs[target_index].page, second_page, "the page selected during the wait is restored");
    assert_eq!(u.app.session.docs[target_index].selection, [second_page_shape], "the restored page keeps its selection");

    u.app.session.active = target_index;
    u.app.session.execute("edit.delete", &json!({})).unwrap();
    let doc = &u.app.session.docs[target_index].doc;
    assert!(doc.node(second_page).unwrap().children.is_empty(), "the next edit acts on the restored page selection");
    assert_eq!(doc.node(first_page).unwrap().children.len(), 1, "the imported object on the queued page remains");
}

#[test]
fn queued_canvas_import_is_cancelled_if_its_page_is_deleted() {
    let dir = Temp::new();
    let path = dir.path("Removed target.svg");
    std::fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#).unwrap();

    let mut session = Session::new();
    let target_uid = session.ds().unwrap().uid;
    session.execute("page.add", &json!({"name": "Keep this page"})).unwrap();
    let target_page = session.page().unwrap();
    session.execute("file.new", &json!({"name": "Other tab"})).unwrap();
    let other_uid = session.ds().unwrap().uid;
    session.active = 0;
    let mut u = Ui::new(session);
    u.app.ui.home = false;
    u.frame(vec![]);
    let pos = u.app.canvas.rect.center();
    let file: egui::DroppedFileHandle = std::sync::Arc::new(Dropped(path));
    u.frame_raw(egui::RawInput { events: vec![Event::PointerMoved(pos)], dropped_files: vec![file], ..Default::default() });
    u.app.session.execute("page.delete", &json!({"id": target_page})).unwrap();
    let other_before = u.app.session.docs.iter().find(|doc| doc.uid == other_uid).unwrap().doc.clone();
    u.app.ui.pending_open_frames = 2;
    crate::pending_open::pending_opens(&mut u.app, &u.ctx);
    assert_eq!(u.app.session.docs.iter().find(|doc| doc.uid == other_uid).unwrap().doc, other_before);
    let target = u.app.session.docs.iter().find(|doc| doc.uid == target_uid).unwrap();
    assert_eq!(target.doc.pages.len(), 1);
    assert!(!target.doc.nodes().any(|node| node.name == "Removed target"));
    assert!(u.app.ui.last_error.as_deref().is_some_and(|error| error.contains("destination page was removed")));
}

#[test]
fn queued_canvas_import_is_cancelled_if_its_document_is_closed() {
    let dir = Temp::new();
    let path = dir.path("Closed target.svg");
    std::fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#).unwrap();

    let mut session = Session::new();
    let target_uid = session.ds().unwrap().uid;
    session.execute("file.new", &json!({"name": "Other tab"})).unwrap();
    let other_uid = session.ds().unwrap().uid;
    session.active = 0;
    let mut u = Ui::new(session);
    u.app.ui.home = false;
    u.frame(vec![]);
    let pos = u.app.canvas.rect.center();
    let file: egui::DroppedFileHandle = std::sync::Arc::new(Dropped(path));
    u.frame_raw(egui::RawInput { events: vec![Event::PointerMoved(pos)], dropped_files: vec![file], ..Default::default() });
    u.frame(vec![]);
    let other_before = u.app.session.docs.iter().find(|doc| doc.uid == other_uid).unwrap().doc.clone();
    let target_index = u.app.session.docs.iter().position(|doc| doc.uid == target_uid).unwrap();
    u.app.session.docs.remove(target_index);
    u.app.session.active = 0;

    while !u.app.ui.pending_opens.is_empty() {
        u.frame(vec![]);
    }
    assert_eq!(u.app.session.docs.len(), 1);
    assert_eq!(u.app.session.ds().unwrap().uid, other_uid);
    assert_eq!(u.app.session.doc().unwrap(), other_before.as_ref());
    assert!(u.app.ui.last_error.as_deref().is_some_and(|error| error.contains("destination document was closed")));
}

#[test]
fn dropping_an_unsupported_file_on_the_home_screen_opens_nothing() {
    let dir = Temp::new();
    let path = dir.path("unsupported.txt");
    std::fs::write(&path, "not a design").unwrap();
    let mut u = first_run();
    u.app.ui.home = true;
    drop_file(&mut u, &path);
    assert!(u.app.session.docs.is_empty());
    assert!(u.app.ui.home);
    assert_eq!(u.app.ui.toast.as_ref().map(|t| t.0.as_str()), Some("Drop a .figcraft, .fig, .jam, .sketch, .json, .svg or image file."));
}

#[test]
fn sketch_files_open_and_drop_as_documents() {
    let p = std::path::Path::new("/tmp/Design.SKETCH");
    assert!(crate::opens(p));
    assert!(crate::is_document(p));
}

#[test]
fn a_jam_file_is_a_document_open_and_drops_take() {
    // FigJam `.jam` files (#1342) open like `.fig` files, from File ▸ Open, a drop or the
    // command line, and a drop on the canvas opens one as a file of its own.
    for name in ["Board.jam", "BOARD.JAM"] {
        let path = std::path::Path::new(name);
        assert!(crate::open::opens(path) && crate::open::is_document(path), "{name}");
    }
}

/// The Preferences dialog can be opened and toggled from the home screen via
/// the `Cmd/Ctrl + ,` shortcut as well as by clicking Preferences in the sidebar.
#[test]
fn home_screen_preferences_shortcut_and_sidebar_access() {
    let _keys = crate::shortcuts_tests::user_keys();
    let mut u = first_run();
    u.app.ui.home = true;
    u.frame(vec![]);
    assert!(!u.app.ui.preferences);

    // Ctrl/Cmd + Comma opens Preferences on the Home screen.
    u.frame(vec![
        Event::Key { key: Key::Comma, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
        Event::Key { key: Key::Comma, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND },
    ]);
    assert!(u.app.ui.preferences, "Ctrl/Cmd+, should open Preferences from the Home screen");

    // Escape closes Preferences.
    press(&mut u, Key::Escape);
    assert!(!u.app.ui.preferences, "Escape should close Preferences");

    // Clicking Preferences in the sidebar opens Preferences.
    let s = shapes(&mut u);
    click(&mut u, text_center(&s, "Preferences"));
    assert!(u.app.ui.preferences, "Clicking Preferences in sidebar should open Preferences");

    // Clicking it again toggles it closed.
    let s = shapes(&mut u);
    click(&mut u, text_center(&s, "Preferences"));
    assert!(!u.app.ui.preferences, "Clicking Preferences in sidebar again should close it");
}

/// Closing the only tab shows the home screen; Shift+Cmd/Ctrl+T there opens its file again, in
/// front of the home screen.
#[test]
fn the_reopen_closed_tab_shortcut_works_on_the_home_screen() {
    let _keys = crate::shortcuts_tests::user_keys();
    let dir = std::env::temp_dir().join(format!("figcraft-home-reopen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("only.figcraft").to_string_lossy().into_owned();
    let mut u = Ui::new(Session::new());
    u.app.run("file.save", json!({"path": path})).unwrap();
    u.app.run("file.close", json!({})).unwrap();
    u.frame(vec![]);
    assert!(u.app.session.docs.is_empty(), "the home screen, nothing open");

    let t = |pressed| Event::Key { key: Key::T, physical_key: None, pressed, repeat: false, modifiers: Modifiers::SHIFT | Modifiers::COMMAND };
    u.frame(vec![t(true), t(false)]);
    u.frame(vec![]);
    let reopened: Vec<_> = u.app.session.docs.iter().map(|d| d.path.clone()).collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(reopened, vec![Some(path)]);
    assert!(!u.app.ui.home, "the reopened file is in front");
}

/// Puts the default keys of these commands back when the test ends, a failing one too.
struct DefaultKeys<'a>(&'a mut Ui, &'static [&'static str]);

impl Drop for DefaultKeys<'_> {
    fn drop(&mut self) {
        for id in self.1 {
            self.0.app.run("pref.shortcut", json!({"id": id, "reset": true}));
        }
    }
}

/// Cmd/Ctrl+, given to Reopen closed tab (taken from Preferences) reopens the closed file on the
/// home screen too, instead of opening Preferences.
#[test]
fn a_key_taken_from_preferences_runs_its_new_command_on_the_home_screen() {
    let _keys = crate::shortcuts_tests::user_keys();
    let dir = std::env::temp_dir().join(format!("figcraft-home-reopen-comma-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("only.figcraft").to_string_lossy().into_owned();
    let mut u = Ui::new(Session::new());
    let u = DefaultKeys(&mut u, &["file.reopenClosed", "app.preferences"]);
    u.0.app.run("pref.shortcut", json!({"id": "file.reopenClosed", "keys": ["Shift+Cmd+T", "Cmd+,"], "replace": true})).unwrap();
    u.0.app.run("file.save", json!({"path": path})).unwrap();
    u.0.app.run("file.close", json!({})).unwrap();
    u.0.frame(vec![]);
    assert!(u.0.app.session.docs.is_empty(), "the home screen, nothing open");

    let comma = |pressed| Event::Key { key: Key::Comma, physical_key: None, pressed, repeat: false, modifiers: Modifiers::COMMAND };
    u.0.frame(vec![comma(true), comma(false)]);
    u.0.frame(vec![]);
    let reopened: Vec<_> = u.0.app.session.docs.iter().map(|d| d.path.clone()).collect();
    let preferences = u.0.app.ui.preferences;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(reopened, vec![Some(path)], "the key's new command ran");
    assert!(!preferences, "Preferences no longer has the key");
}

/// One press is one step back through the closed tabs, also when egui reruns the frame: with the
/// last closed file gone, the press only reports it and the file closed before stays closed.
#[test]
fn a_discarded_pass_does_not_reopen_a_second_tab_on_the_home_screen() {
    let _keys = crate::shortcuts_tests::user_keys();
    let dir = std::env::temp_dir().join(format!("figcraft-home-reopen-discard-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.figcraft").to_string_lossy().into_owned();
    let gone = dir.join("gone.figcraft").to_string_lossy().into_owned();
    let mut u = Ui::new(Session::new());
    u.app.run("file.save", json!({"path": first})).unwrap();
    u.app.run("file.new", json!({})).unwrap();
    u.app.run("file.save", json!({"path": gone})).unwrap();
    // First, then the one that will be gone: that is the last closed.
    u.app.run("file.close", json!({"index": 0})).unwrap();
    u.app.run("file.close", json!({"index": 0})).unwrap();
    std::fs::remove_file(&gone).unwrap();
    u.frame(vec![]);
    assert!(u.app.session.docs.is_empty(), "the home screen, nothing open");

    let t = |pressed| Event::Key { key: Key::T, physical_key: None, pressed, repeat: false, modifiers: Modifiers::SHIFT | Modifiers::COMMAND };
    u.frame_raw_with_discard(egui::RawInput { events: vec![t(true), t(false)], ..Default::default() });
    u.frame(vec![]);
    let opened = u.app.session.docs.len();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(opened, 0, "the missing file is reported; the one closed before it waits for the next press");
}

#[test]
fn the_organization_section_shows_for_everyone_in_an_organization() {
    let mut u = first_run();
    let s = shapes(&mut u);
    assert!(!has_text(&s, "Organization"), "signed out: no Organization section");
    // A member who manages nothing gets the section too (to read who is in it).
    u.app.ui.home_view.orgs.member = true;
    let s = shapes(&mut u);
    let top = |s: &[Shape], label: &str| text_center(s, label).y;
    assert!(top(&s, "Templates") < top(&s, "Organization"), "below the other sections");
    click(&mut u, text_center(&s, "Organization"));
    assert_eq!(u.app.ui.home_view.section, Section::Organization);
    assert_eq!(u.app.inspect()["homeSection"], "organization");
    // Not signed in to a server: it says where to sign in instead of asking a server.
    let s = shapes(&mut u);
    assert!(has_text(&s, "Sign in to the server for online sharing in Preferences to manage your organization."));
    assert!(u.app.ui.orgs.is_none());
}

/// Signed in as the owner of an organization with an admin and a pending member: the Organization
/// page lists the people under tabs a screen reader reads as tabs, lets the owner change everyone's
/// role but their own (a named menu per other person), marks the pending invitation, and its
/// search narrows the rows.
#[test]
fn the_organization_page_lists_people_under_tabs_and_searches_them() {
    let mut u = first_run();
    let server = "ws://127.0.0.1:9/".to_string();
    u.app.session.prefs.publish_server = server.clone();
    u.app.session.prefs.accounts.push(figcraft_engine::account::SignedIn {
        server: server.clone(),
        email: "ada@example.com".into(),
        name: "Ada".into(),
        ..Default::default()
    });
    let org = json!({"org": "o1", "name": "Studio", "role": "owner", "server": server, "people": [
        {"email": "ada@example.com", "name": "Ada", "role": "owner", "added": 1},
        {"email": "carol@example.com", "name": "", "role": "admin", "added": 1},
        {"email": "bob@example.com", "name": "", "role": "member", "pending": true, "added": 1},
    ]});
    u.app.ui.orgs = Some(crate::dialogs::OrgsUi {
        server: server.clone(),
        account: "ada@example.com".into(),
        orgs: Some(vec![org.clone()]),
        selected: Some("o1".into()),
        detail: Some(org),
        groups: Some(vec![]),
        projects: Some(vec![]),
        ..Default::default()
    });
    u.app.ui.home_view.orgs = crate::home::org_admin::OrgCheck::answered(&server, "ada@example.com", true);
    u.app.ui.home_view.section = Section::Organization;
    u.ctx.enable_accesskit();
    let s = settle(&mut u);
    assert!(has_text(&s, "carol@example.com") && has_text(&s, "bob@example.com") && has_text(&s, "Invited"), "bob hasn't signed in yet");
    let nodes: Vec<_> = u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect();
    let tab = |label: &str| nodes.iter().find(|n| n.role() == Role::Tab && n.label() == Some(label)).unwrap_or_else(|| panic!("no tab {label}"));
    for label in ["People", "Groups", "Activity", "Settings"] {
        assert_eq!(tab(label).is_selected(), Some(label == "People"), "{label}");
    }
    let named = |label: &str| nodes.iter().any(|n| n.label() == Some(label));
    assert!(named("Actions for carol@example.com") && named("Actions for bob@example.com"), "a named menu for each other person");
    assert!(!named("Actions for Ada"), "no menu on your own row");
    u.app.ui.home_view.org_page.query = "bob".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "bob@example.com") && !has_text(&s, "carol@example.com"), "the search keeps the matching rows");
}

/// Signed in to `server` as Ada, with `org` (an `org.info` answer, its role yours) the only one,
/// and the server's answer about who makes organizations.
fn in_org(u: &mut Ui, org: Value, policy: Value) {
    let server = "ws://127.0.0.1:9/".to_string();
    u.app.session.prefs.publish_server = server.clone();
    u.app.session.prefs.accounts.push(figcraft_engine::account::SignedIn {
        server: server.clone(),
        email: "ada@example.com".into(),
        name: "Ada".into(),
        ..Default::default()
    });
    let orgs = if org.is_null() { vec![] } else { vec![org.clone()] };
    u.app.ui.orgs = Some(crate::dialogs::OrgsUi {
        server: server.clone(),
        account: "ada@example.com".into(),
        selected: orgs.first().and_then(|o| o["org"].as_str()).map(str::to_string),
        detail: (!org.is_null()).then_some(org),
        orgs: Some(orgs),
        policy: Some(policy),
        groups: Some(vec![]),
        projects: Some(vec![]),
        my_files: Some(vec![]),
        shared_with_me: Some(vec![]),
        ..Default::default()
    });
    u.app.ui.home_view.orgs = crate::home::org_admin::OrgCheck::answered(&server, "ada@example.com", false);
    u.app.ui.home_view.section = Section::Organization;
}

fn nodes(u: &mut Ui) -> Vec<egui::accesskit::Node> {
    u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect()
}

/// A member reads the organization: who is in it and its tabs, but no invitations, no role menus
/// and no activity.
#[test]
fn a_member_reads_the_organization_without_managing_it() {
    let mut u = first_run();
    let org = json!({"org": "o1", "name": "Studio", "role": "member", "people": [
        {"email": "ada@example.com", "name": "Ada", "role": "member", "added": 1},
        {"email": "carol@example.com", "name": "Carol", "role": "owner", "added": 1},
    ]});
    in_org(&mut u, org, json!({"create": false}));
    u.ctx.enable_accesskit();
    let s = settle(&mut u);
    assert!(has_text(&s, "Carol") && has_text(&s, "Only its owners and admins change it."));
    let n = nodes(&mut u);
    assert!(!n.iter().any(|n| n.label() == Some("Invite people")), "no invitations for a member");
    assert!(!n.iter().any(|n| n.label().is_some_and(|l| l.starts_with("Actions for"))), "no role menus");
    assert!(n.iter().any(|n| n.role() == Role::Tab && n.label() == Some("People")));
    assert!(!n.iter().any(|n| n.role() == Role::Tab && n.label() == Some("Activity")), "the activity is the managers'");
    assert!(n.iter().any(|n| n.role() == Role::ComboBox && n.label().is_some_and(|l| l.starts_with("Organization: Studio"))), "a named switcher");
}

/// With no organization, the page says who makes them: where the server's administrators do, it
/// offers its admin dashboard (to an administrator) instead of a New organization button that
/// would be refused; where anyone may, it offers New organization….
#[test]
fn with_no_organization_the_page_says_who_makes_them() {
    let mut u = first_run();
    in_org(&mut u, Value::Null, json!({"create": false, "dashboard": "https://kligma.example.com/admin/"}));
    let s = settle(&mut u);
    assert!(has_text(&s, "Open admin dashboard") && !has_text(&s, "New organization…"));
    assert!(texts(&s).iter().any(|(t, _, _)| t.starts_with("Organizations are created by your server")));

    let mut u = first_run();
    in_org(&mut u, Value::Null, json!({"create": false, "dashboard": null}));
    let s = settle(&mut u);
    assert!(!has_text(&s, "Open admin dashboard") && !has_text(&s, "New organization…"), "nothing to press but Check again");

    let mut u = first_run();
    in_org(&mut u, Value::Null, json!({"create": true}));
    let s = settle(&mut u);
    assert!(has_text(&s, "New organization…") && !has_text(&s, "Open admin dashboard"));
    click(&mut u, text_center(&s, "New organization…"));
    let s = settle(&mut u);
    assert!(has_text(&s, "Create organization"), "a window asks for its name");
}

/// The Invite window takes several addresses at once, refuses what isn't one (saying which), and
/// sends nothing until every word is an address.
#[test]
fn the_invite_window_takes_several_addresses_and_names_the_bad_ones() {
    let (good, bad) = crate::home::org_admin::addresses("Ana@Example.com, luis@partner.co\nana@example.com; nope");
    assert_eq!(good, ["ana@example.com", "luis@partner.co"], "lower case, each once");
    assert_eq!(bad, ["nope"]);
    let mut u = first_run();
    let org = json!({"org": "o1", "name": "Studio", "role": "owner", "people": [
        {"email": "ada@example.com", "name": "Ada", "role": "owner", "added": 1},
    ]});
    in_org(&mut u, org, json!({"create": false}));
    let s = settle(&mut u);
    click(&mut u, text_center(&s, "Invite people"));
    u.app.ui.home_view.org_page.invite.as_mut().unwrap().emails = "ana@example.com, nope".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "Not an email address: nope") && has_text(&s, "Send invitation"));
    u.app.ui.home_view.org_page.invite.as_mut().unwrap().emails = "ana@example.com\nluis@partner.co".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "Send 2 invitations"), "the button counts them");
}

/// Signing in as someone else on the same server shows their organizations, not the last person's.
#[test]
fn another_sign_in_on_the_same_server_asks_for_its_own_organizations() {
    let mut u = first_run();
    let org = json!({"org": "o1", "name": "Studio", "role": "owner", "people": []});
    in_org(&mut u, org, json!({"create": false}));
    let s = settle(&mut u);
    assert!(has_text(&s, "Studio"));
    u.app.session.prefs.accounts.clear();
    u.app.session.prefs.accounts.push(figcraft_engine::account::SignedIn {
        server: "ws://127.0.0.1:9/".into(),
        email: "eve@example.com".into(),
        name: "Eve".into(),
        ..Default::default()
    });
    // The sidebar's look already answered for Eve (no server here to ask).
    u.app.ui.home_view.orgs = crate::home::org_admin::OrgCheck::answered("ws://127.0.0.1:9/", "eve@example.com", false);
    let s = shapes(&mut u);
    assert!(!has_text(&s, "Studio"), "Ada's organization is gone");
    assert_eq!(u.app.ui.orgs.as_ref().map(|o| o.account.as_str()), Some("eve@example.com"), "asked again, for Eve");
}

/// Deleting an organization waits for its name to be typed: the button stays off until it is.
#[test]
fn deleting_an_organization_waits_for_its_name() {
    let mut u = first_run();
    let org = json!({"org": "o1", "name": "Studio", "role": "owner", "people": [
        {"email": "ada@example.com", "name": "Ada", "role": "owner", "added": 1},
    ]});
    in_org(&mut u, org, json!({"create": false}));
    let page = &mut u.app.ui.home_view.org_page;
    page.tab = crate::home::org_admin::OrgTab::Settings;
    page.confirm_delete = true;
    u.ctx.enable_accesskit();
    settle(&mut u);
    let off = |u: &mut Ui| nodes(u).iter().find(|n| n.label() == Some("Delete Studio")).map(|n| n.is_disabled()).expect("a Delete Studio button");
    assert!(off(&mut u), "nothing typed: off");
    u.app.ui.home_view.org_page.delete_typed = "Studi".into();
    settle(&mut u);
    assert!(off(&mut u), "not the name: off");
    u.app.ui.home_view.org_page.delete_typed = "Studio".into();
    settle(&mut u);
    assert!(!off(&mut u), "the name: on");
}

/// The Design system tab: the official library is a card with its actions, it shows no review
/// rules (the organization's aren't edited here), a bad documentation address says why and keeps
/// Save changes off, and a change shows as unsaved.
#[test]
fn the_design_system_tab_shows_its_parts_and_checks_what_is_typed() {
    let mut u = first_run();
    let org = json!({"org": "o1", "name": "Studio", "role": "owner", "people": [
        {"email": "ada@example.com", "name": "Ada", "role": "owner", "added": 1},
    ]});
    in_org(&mut u, org, json!({"create": false}));
    let design = json!({"org": "o1", "editable": true, "library": {"file": "f1", "name": "Kit"},
        "choices": [{"file": "f1", "name": "Kit", "version": 3}], "docs": null, "guidelines": "",
        "review": {"preset": "strict", "grid": 8, "radii": [8, 16], "brand": ["#3366ff"], "disabled": []}});
    let page = &mut u.app.ui.home_view.org_page;
    page.tab = crate::home::org_admin::OrgTab::DesignSystem;
    page.prime_design("o1", design);
    u.ctx.enable_accesskit();
    let s = settle(&mut u);
    assert!(has_text(&s, "Kit") && has_text(&s, "Official library · version 3"));
    let found = nodes(&mut u);
    let named = |label: &str| found.iter().find(|n| n.label().is_some_and(|l| l.starts_with(label))).cloned();
    for label in ["Change…", "Open", "Documentation link", "Guidelines for agents"] {
        assert!(named(label).is_some(), "{label}");
    }
    assert!(!has_text(&s, "Review rules") && !has_text(&s, "Strict"), "no organization review rules");
    assert!(named("Save changes").is_some_and(|n| n.is_disabled()), "nothing changed: Save changes is off");

    u.app.ui.home_view.org_page.design_form.docs_url = "design.example.com".into();
    let s = settle(&mut u);
    assert!(has_text(&s, "Use a full https:// address, like https://design.example.com."));
    let found = nodes(&mut u);
    assert!(found.iter().any(|n| n.label() == Some("Unsaved changes")), "the change shows as unsaved");
    assert!(found.iter().any(|n| n.label() == Some("Save changes") && n.is_disabled()), "a bad address keeps it off");

    u.app.ui.home_view.org_page.design_form.docs_url = "https://design.example.com".into();
    settle(&mut u);
    let found = nodes(&mut u);
    assert!(found.iter().any(|n| n.label() == Some("Save changes") && !n.is_disabled()), "a good change can be saved");

    // The library window lists the files that publish a library, each a choice.
    u.app.ui.home_view.org_page.library_window = Some(crate::home::org_admin::LibraryWindow::default());
    settle(&mut u);
    let found = nodes(&mut u);
    assert!(found.iter().any(|n| n.role() == Role::RadioButton && n.label().is_some_and(|l| l.starts_with("Kit · version 3"))));
}

/// A member reads the design system: no fields and no buttons that change it, and a note saying who
/// does.
#[test]
fn a_member_reads_the_design_system() {
    let mut u = first_run();
    let org = json!({"org": "o1", "name": "Studio", "role": "member", "people": [
        {"email": "ada@example.com", "name": "Ada", "role": "member", "added": 1},
    ]});
    in_org(&mut u, org, json!({"create": false}));
    let design = json!({"org": "o1", "editable": false, "library": null, "choices": [],
        "docs": {"url": "https://design.example.com", "label": "Brand guide"}, "guidelines": "Plain words.",
        "review": {"preset": "recommended", "radii": [], "brand": [], "disabled": []}});
    let page = &mut u.app.ui.home_view.org_page;
    page.tab = crate::home::org_admin::OrgTab::DesignSystem;
    page.prime_design("o1", design);
    u.ctx.enable_accesskit();
    let s = settle(&mut u);
    assert!(has_text(&s, "Only the organization's owners and admins change it.") && has_text(&s, "Brand guide") && has_text(&s, "Plain words."));
    let found = nodes(&mut u);
    for label in ["Save changes", "Choose an organization file…", "Upload a Kligma file…", "Documentation link"] {
        assert!(!found.iter().any(|n| n.label().is_some_and(|l| l.starts_with(label))), "a member gets no {label}");
    }
}

/// Only https addresses are kept as the design system's documentation.
#[test]
fn design_system_documentation_is_an_https_address() {
    use crate::home::org_admin::docs_url_problem;
    assert!(docs_url_problem("").is_none() && docs_url_problem("https://design.example.com/kit").is_none());
    assert!(docs_url_problem("http://design.example.com").is_some() && docs_url_problem("https://localhost").is_some());
}

/// The Skills tab lists the organization's skills with a named button to read each one (and to
/// use its component mappings when it has them); only those who may change them get Delete and
/// Upload.
#[test]
fn the_skills_tab_lists_each_skill_and_changes_only_for_admins() {
    let mut u = first_run();
    let server = "ws://127.0.0.1:9/".to_string();
    u.app.session.prefs.publish_server = server.clone();
    u.app.session.prefs.accounts.push(figcraft_engine::account::SignedIn {
        server: server.clone(),
        email: "ada@example.com".into(),
        name: "Ada".into(),
        ..Default::default()
    });
    let org = json!({"org": "o1", "name": "Studio", "role": "owner", "server": server, "people": [
        {"email": "ada@example.com", "name": "Ada", "role": "owner", "added": 1},
    ]});
    u.app.ui.orgs = Some(crate::dialogs::OrgsUi {
        server: server.clone(),
        account: "ada@example.com".into(),
        orgs: Some(vec![org.clone()]),
        selected: Some("o1".into()),
        detail: Some(org),
        groups: Some(vec![]),
        projects: Some(vec![]),
        ..Default::default()
    });
    u.app.ui.home_view.orgs = crate::home::org_admin::OrgCheck::answered(&server, "ada@example.com", true);
    u.app.ui.home_view.section = Section::Organization;
    let list = |editable: bool| {
        json!({"org": "o1", "editable": editable, "skills": [
            {"skill": "k1", "name": "Web", "description": "Implement in the Nuxt app", "files": ["references/tokens.md"], "mappings": true, "by": "ada@example.com"},
            {"skill": "k2", "name": "Copy", "description": "How we write", "files": [], "mappings": false, "by": "ada@example.com"},
        ]})
    };
    u.app.ui.home_view.org_page.tab = crate::home::org_admin::OrgTab::Skills;
    u.app.ui.home_view.org_page.prime_skills("o1", list(true));
    u.ctx.enable_accesskit();
    let s = settle(&mut u);
    assert!(has_text(&s, "Web") && has_text(&s, "Implement in the Nuxt app · 1 files · component mappings · ada@example.com"));
    let named = |u: &mut Ui, label: &str| {
        u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().any(|(_, n)| n.label() == Some(label))
    };
    assert!(named(&mut u, "Read Web") && named(&mut u, "Use Web in the open file") && named(&mut u, "Delete Web") && named(&mut u, "Upload .skill…"));
    assert!(!named(&mut u, "Use Copy in the open file"), "a skill without mappings has nothing to use");
    u.app.ui.home_view.org_page.prime_skills("o1", list(false));
    settle(&mut u);
    assert!(named(&mut u, "Read Web") && !named(&mut u, "Delete Web") && !named(&mut u, "Upload .skill…"), "members read them, not change them");
    assert!(!named(&mut u, "Import from Claude Code…"));
    u.app.ui.home_view.org_page.prime_skills("o1", list(true));
    settle(&mut u);
    assert!(named(&mut u, "Import from Claude Code…"));

    // Claude Code's skill folders, as the window lists them: each importable one chosen, the one
    // the organization has already marked as replaced, and a broken one saying why.
    let dir = std::env::temp_dir().join(format!("figcraft-cc-skills-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (folder, text) in [
        ("web", "---\nname: Web\ndescription: Implement in the Nuxt app\n---\nUse components/ui.\n"),
        ("mobile", "---\nname: Mobile\ndescription: Implement in the Flutter app\n---\nUse lib/ui.\n"),
        ("broken", "no header"),
    ] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("SKILL.md"), text).unwrap();
    }
    let found = u.app.run("org.scanSkills", json!({"path": dir.to_string_lossy()})).unwrap();
    u.app.ui.home_view.org_page.import = Some(crate::home::org_admin::ImportWindow::with(found));
    let s = settle(&mut u);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(has_text(&s, "Replaces the organization's skill of the same name."), "Web is the organization's already");
    assert!(crate::live_tests::texts(&s).iter().any(|(t, ..)| t.starts_with("Can't be imported:")), "the broken one says why");
    assert!(named(&mut u, "Web") && named(&mut u, "Mobile") && named(&mut u, "Import (2)") && named(&mut u, "Choose another folder…"));
}

/// Home ▸ Projects shows the organization's projects as folders, each a button named after its
/// project with its files' names on its tiles; a click opens the folder on its files, and Escape
/// goes back. The section is in the sidebar for a member, not only for owners and admins.
#[test]
fn projects_show_as_folders_that_open_on_their_files() {
    let mut u = first_run();
    let server = "ws://127.0.0.1:9/".to_string();
    u.app.session.prefs.publish_server = server.clone();
    u.app.session.prefs.accounts.push(figcraft_engine::account::SignedIn {
        server: server.clone(),
        email: "ada@example.com".into(),
        name: "Ada".into(),
        // Opening a folder asks the server for its files: a sign-in that can be renewed stays.
        refresh: "refresh".into(),
        ..Default::default()
    });
    let org = json!({"org": "o1", "name": "Studio", "role": "member", "server": server, "people": [
        {"email": "ada@example.com", "name": "Ada", "role": "member", "added": 1},
    ]});
    let projects = vec![
        json!({"project": "p1", "org": "o1", "name": "Mobile app", "access": "edit", "files": 1, "created": 1}),
        json!({"project": "p2", "org": "o1", "name": "Brand", "access": "view", "files": 0, "created": 1}),
    ];
    u.app.ui.orgs = Some(crate::dialogs::OrgsUi {
        server: server.clone(),
        account: "ada@example.com".into(),
        orgs: Some(vec![org.clone()]),
        selected: Some("o1".into()),
        detail: Some(org),
        groups: Some(vec![]),
        projects: Some(projects),
        ..Default::default()
    });
    u.app.ui.home_view.orgs = crate::home::org_admin::OrgCheck::answered(&server, "ada@example.com", false);
    u.app.ui.home_view.section = Section::OrgProjects;
    let page = &mut u.app.ui.home_view.org_page;
    page.previews.insert("p1".into(), vec![json!({"file": "f1", "name": "Sign-in screen", "updated": 1})]);
    page.previews.insert("p2".into(), vec![]);
    page.previewed.insert("p1".into(), 1);
    page.previewed.insert("p2".into(), 0);
    u.ctx.enable_accesskit();
    let s = settle(&mut u);
    assert!(texts(&s).iter().any(|(t, _, _)| t.starts_with("Sign-in")), "a folder's tile names its file (cut to fit)");
    assert!(has_text(&s, "Organization") && has_text(&s, "Projects"), "a member gets both sections");
    let nodes: Vec<_> = u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect();
    for name in ["Mobile app", "Brand"] {
        assert!(nodes.iter().any(|n| n.role() == Role::Button && n.label() == Some(name)), "a button for folder {name}");
    }
    // The sidebar lists the projects too (left of 240 points), each a tab.
    for name in ["Mobile app", "Brand"] {
        assert!(nodes.iter().any(|n| n.role() == Role::Tab && n.label() == Some(name)), "a sidebar tab for {name}");
    }
    let main = |s: &[egui::Shape], text: &str| texts(s).into_iter().find(|(t, p, _)| t == text && p.x >= 240.0).map(|(_, p, size)| p + size / 2.0);
    click(&mut u, main(&s, "Mobile app").unwrap());
    assert_eq!(u.app.ui.home_view.org_page.folder.as_deref(), Some("p1"));
    let s = settle(&mut u);
    assert!(has_text(&s, "Sign-in screen") && main(&s, "Brand").is_none(), "the open folder shows its own files");
    press(&mut u, Key::Escape);
    assert_eq!(u.app.ui.home_view.org_page.folder, None, "Escape goes back to the folders");
    // A project in the sidebar opens its folder, from any section.
    u.app.ui.home_view.section = Section::Recents;
    let s = settle(&mut u);
    let (_, p, size) = texts(&s).into_iter().find(|(t, p, _)| t == "Brand" && p.x < 240.0).expect("Brand in the sidebar");
    click(&mut u, p + size / 2.0);
    assert_eq!((u.app.ui.home_view.section, u.app.ui.home_view.org_page.folder.as_deref()), (Section::OrgProjects, Some("p2")));
    // The home search finds projects by name and the files of the folders listed.
    u.app.ui.home_view.file_query = "sign-in".into();
    let s = settle(&mut u);
    assert!(main(&s, "Sign-in screen").is_some() && main(&s, "Mobile app").is_some(), "a file names its project");
    u.app.ui.home_view.file_query = "bra".into();
    let s = settle(&mut u);
    assert!(main(&s, "Brand").is_some() && main(&s, "Sign-in screen").is_none());
}

/// Projects are the only folders: no local All projects, All folders or Favorites in the sidebar,
/// and Projects is there while signed out, asking to sign in.
#[test]
fn projects_ask_to_sign_in_and_are_the_only_folders() {
    let mut u = first_run();
    u.app.session.prefs.publish_server = "ws://127.0.0.1:9/".into();
    let s = settle(&mut u);
    for gone in ["All projects", "All folders", "Favorites"] {
        assert!(!has_text(&s, gone), "{gone}");
    }
    assert!(!has_text(&s, "Organization"), "signed out: no organization to manage");
    click(&mut u, text_center(&s, "Projects"));
    assert_eq!(u.app.ui.home_view.section, Section::OrgProjects);
    assert_eq!(Section::parse("orgProjects"), Some(Section::OrgProjects));
    let s = settle(&mut u);
    assert!(has_text(&s, "Sign in to see your organization's projects."));
    let (_, p, size) = texts(&s).into_iter().rev().find(|(t, p, _)| t == "Sign in" && p.x >= 240.0).expect("a Sign in button on the page");
    click(&mut u, p + size / 2.0);
    assert!(u.app.ui.sign_in.is_some(), "it opens the Sign in window");
}

/// A file card in an open folder has a menu (named after the file) whose Move to another project…
/// opens the Move to project window: the projects it can go into as radio buttons, the one it is
/// in marked and not choosable, and the button named after the project chosen.
#[test]
fn a_file_card_moves_to_another_project_through_its_menu() {
    let mut u = first_run();
    let server = "ws://127.0.0.1:9/".to_string();
    u.app.session.prefs.publish_server = server.clone();
    u.app.session.prefs.accounts.push(figcraft_engine::account::SignedIn {
        server: server.clone(),
        email: "ada@example.com".into(),
        name: "Ada".into(),
        ..Default::default()
    });
    let org = json!({"org": "o1", "name": "Studio", "role": "admin", "server": server, "people": []});
    let project = |id: &str, name: &str, files: u64| json!({"project": id, "org": "o1", "name": name, "access": "edit", "yours": "edit", "files": files, "created": 1});
    u.app.ui.orgs = Some(crate::dialogs::OrgsUi {
        server: server.clone(),
        account: "ada@example.com".into(),
        orgs: Some(vec![org.clone()]),
        selected: Some("o1".into()),
        detail: Some(org),
        groups: Some(vec![]),
        projects: Some(vec![project("p1", "Mobile app", 1), project("p2", "Brand", 0)]),
        my_files: Some(vec![]),
        shared_with_me: Some(vec![]),
        ..Default::default()
    });
    u.app.ui.home_view.orgs = crate::home::org_admin::OrgCheck::answered(&server, "ada@example.com", true);
    u.app.ui.home_view.section = Section::OrgProjects;
    let page = &mut u.app.ui.home_view.org_page;
    page.previews.insert("p1".into(), vec![json!({"file": "f1", "name": "Sign-in screen", "updated": 1})]);
    page.previews.insert("p2".into(), vec![]);
    page.previewed.insert("p1".into(), 1);
    page.previewed.insert("p2".into(), 0);
    page.folder = Some("p1".into());
    u.ctx.enable_accesskit();
    settle(&mut u);
    let nodes = |u: &mut Ui| -> Vec<egui::accesskit::Node> {
        u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect()
    };
    let centre = |n: &egui::accesskit::Node| {
        let b = n.bounds().unwrap();
        egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
    };
    let all = nodes(&mut u);
    let more = all.iter().find(|n| n.label() == Some("More for Sign-in screen")).expect("the card's menu button");
    click(&mut u, centre(more));
    let s = settle(&mut u);
    click(&mut u, text_center(&s, "Move to another project…"));
    settle(&mut u);
    assert!(u.app.ui.move_to_project.is_some(), "the window is open");
    let all = nodes(&mut u);
    let radio = |label: &str| all.iter().find(|n| n.role() == Role::RadioButton && n.label() == Some(label));
    assert!(radio("Mobile app (here now)").is_some(), "the project it is in, marked");
    let brand = radio("Brand").expect("the other project, to choose");
    click(&mut u, centre(brand));
    settle(&mut u);
    assert_eq!(u.app.ui.move_to_project.as_ref().and_then(|w| w.chosen.clone()).as_deref(), Some("p2"));
    assert!(nodes(&mut u).iter().any(|n| n.role() == Role::Button && n.label() == Some("Move to Brand")));
    press(&mut u, Key::Escape);
    assert!(u.app.ui.move_to_project.is_none(), "Escape closes it");
}

/// The sidebar's foot shows your account: signed out, a Sign in button; signed in, your name and
/// that you are signed in to the server, as a named menu button.
#[test]
fn the_sidebar_shows_sign_in_and_then_who_you_are() {
    let mut u = first_run();
    let server = "ws://127.0.0.1:9/".to_string();
    u.app.session.prefs.publish_server = server.clone();
    u.ctx.enable_accesskit();
    let s = settle(&mut u);
    assert!(has_text(&s, "Sign in"), "signed out: the call to sign in");
    let named = |u: &mut Ui, role: Role, label: &str| {
        let nodes: Vec<_> = u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect();
        nodes.iter().any(|n| n.role() == role && n.label() == Some(label))
    };
    assert!(named(&mut u, Role::Button, "Sign in"));

    u.app.session.prefs.accounts.push(figcraft_engine::account::SignedIn {
        server: server.clone(),
        email: "ada@example.com".into(),
        name: "Ada".into(),
        // The sidebar asks the server for the organization's projects: a sign-in that can be
        // renewed stays.
        refresh: "refresh".into(),
        ..Default::default()
    });
    u.app.ui.home_view.orgs = crate::home::org_admin::OrgCheck::answered(&server, "ada@example.com", false);
    // With a picture too: it is drawn round, from a texture.
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 40, 90, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    use base64::Engine as _;
    u.app.session.prefs.profile_photo = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
    let s = settle(&mut u);
    assert!(has_text(&s, "Ada") && has_text(&s, "Signed in · 127.0.0.1:9") && !has_text(&s, "Sign in"));
    assert!(s.iter().any(|sh| matches!(sh, Shape::Mesh(m) if m.texture_id != egui::TextureId::default())), "the picture is drawn");
    let menu = u
        .frame_output(vec![])
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .any(|(_, n)| n.label() == Some("Ada, signed in to 127.0.0.1:9"));
    assert!(menu, "your account is a menu button named with your name and server");
}

/// A server that signs people in only with a password gets only the password form: no button to
/// sign in in the browser. One that has an identity provider too gets both.
#[test]
fn the_sign_in_window_offers_only_what_the_server_signs_in_with() {
    use crate::dialogs::sign_in::SignInUi;
    let mut u = first_run();
    let choose = "https://auth.example.test/accounts/password/reset/";
    let password_only = json!({"provider": false, "password": true, "passwordService": "https://auth.example.test", "choosePassword": choose});
    u.app.ui.sign_in = Some(SignInUi::answered("ws://127.0.0.1:9/", password_only));
    // A window lays itself out on its first frame and shows on the next.
    u.frame(vec![]);
    let s = shapes(&mut u);
    assert!(has_text(&s, "Password") && has_text(&s, "First time? Choose your password"), "the password form: {:?}", texts(&s));
    assert!(!texts(&s).iter().any(|(t, _, _)| t.starts_with("Continue in the browser")), "no browser sign-in");
    let both = json!({"provider": true, "issuer": "https://auth.example.test", "password": true, "choosePassword": choose});
    u.app.ui.sign_in = Some(SignInUi::answered("ws://127.0.0.1:9/", both));
    u.frame(vec![]);
    let s = shapes(&mut u);
    assert!(texts(&s).iter().any(|(t, _, _)| t.starts_with("Continue in the browser")), "with a provider, the browser too");
}

#[test]
fn the_password_shows_with_the_eye_button_and_a_kept_one_needs_no_typing() {
    use crate::dialogs::sign_in::SignInUi;
    let mut u = first_run();
    let kept = json!({"provider": false, "password": true, "choosePassword": null, "remembered": {"login": "ada", "password": true}});
    u.app.ui.sign_in = Some(SignInUi::answered("ws://127.0.0.1:9/", kept));
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    let s = shapes(&mut u);
    assert!(
        has_text(&s, "ada") && has_text(&s, "Saved on this computer") && has_text(&s, "Forget saved password"),
        "the kept sign-in: {:?}",
        texts(&s)
    );
    let eye = |u: &mut Ui| {
        let nodes: Vec<_> = u.frame_output(vec![]).platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect();
        let node = nodes.into_iter().find(|n| n.label() == Some("Show password")).expect("a button named Show password");
        assert_eq!(node.role(), Role::Button);
        node.toggled() == Some(egui::accesskit::Toggled::True)
    };
    assert!(!eye(&mut u), "hidden at first");
    // The window has the keyboard: Tab reaches the eye button from its first field, without walking
    // the screen behind it; Space presses it and the password shows.
    assert_eq!(crate::a11y::focused_name(&u.ctx), "User name", "the form has the keyboard");
    let mut reached = false;
    for _ in 0..3 {
        press(&mut u, Key::Tab);
        if crate::a11y::focused_name(&u.ctx) == "Show password" {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab never reached the eye button");
    press(&mut u, Key::Space);
    u.frame(vec![]);
    assert!(eye(&mut u), "pressed: the password shows");
}
