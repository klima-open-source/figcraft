//! Your account at the foot of the Home sidebar, above Preferences. Signed in to the server for
//! online sharing: your picture (or initials) with a dot that says you are signed in, your name and
//! "Signed in · server"; a click opens a menu (change or remove the picture, Organizations…, sign
//! out). Signed out: a Sign in button (the same `account.signIn` as Preferences ▸ Account), or,
//! while the browser is open on the sign-in page, a line saying so with Cancel. With online
//! sharing off, a button to set it up in Preferences.
//!
//! The picture is yours on this computer (`account.setPhoto`, kept with the preferences): the
//! identity provider sends no picture.

use std::hash::{Hash, Hasher};

use egui::{Align2, Color32, CornerRadius, Id, Pos2, Rect, Sense, Ui, pos2, vec2};
use serde_json::json;

use crate::FigApp;
use crate::a11y;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{Tokens, regular, semibold};
use crate::widgets;

/// The block's height.
pub(crate) const HEIGHT: f32 = 44.0;

const SIGN_IN: &str = "account.signIn";

/// The host of a server address, for a short line ("collab.example.com").
fn host(server: &str) -> &str {
    let s = server.split("://").nth(1).unwrap_or(server);
    s.split(['/', '?']).next().unwrap_or(s)
}

/// Your picture as a texture, made once per picture (kept with the context by the picture's hash).
fn photo_texture(ui: &Ui, b64: &str) -> Option<egui::TextureHandle> {
    if b64.is_empty() {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b64.hash(&mut h);
    let key = h.finish();
    let id = Id::unique("profile_photo_texture");
    if let Some((k, tex)) = ui.ctx().data(|d| d.get_temp::<(u64, egui::TextureHandle)>(id))
        && k == key
    {
        return Some(tex);
    }
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let rgba = image::load_from_memory(&png).ok()?.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    let tex = ui.ctx().load_texture("profile_photo", img, egui::TextureOptions::LINEAR);
    ui.ctx().data_mut(|d| d.insert_temp(id, (key, tex.clone())));
    Some(tex)
}

/// A round picture: `tex` drawn in the circle at `c` of radius `r` (a fan of triangles).
fn round_image(ui: &Ui, tex: &egui::TextureHandle, c: Pos2, r: f32) {
    const STEPS: u32 = 48;
    let mut mesh = egui::Mesh::with_texture(tex.id());
    // The centre, then the rim (`colored_vertex` is for untextured meshes).
    mesh.vertices.push(egui::epaint::Vertex { pos: c, uv: pos2(0.5, 0.5), color: Color32::WHITE });
    for i in 0..=STEPS {
        let a = std::f32::consts::TAU * i as f32 / STEPS as f32;
        let (s, co) = a.sin_cos();
        let idx = mesh.vertices.len() as u32;
        mesh.vertices.push(egui::epaint::Vertex {
            pos: pos2(c.x + r * co, c.y + r * s),
            uv: pos2(0.5 + 0.5 * co, 0.5 + 0.5 * s),
            color: Color32::WHITE,
        });
        if i > 0 {
            mesh.add_triangle(0, idx - 1, idx);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Your picture, or your initials in your colour, in the circle at `c`.
pub(crate) fn avatar(ui: &Ui, c: Pos2, r: f32, name: &str, email: &str, photo: &str) {
    match photo_texture(ui, photo) {
        Some(tex) => round_image(ui, &tex, c, r),
        None => crate::live::avatar(ui.painter(), c, r, name, crate::canvas::comments::author_color(email)),
    }
}

/// Choose a picture file and make it your profile photo.
fn choose_photo(app: &mut FigApp) {
    app.pick_open(tr("Choose a profile photo"), &["png", "jpg", "jpeg", "webp", "gif"], |app, path| {
        if app.run("account.setPhoto", json!({"path": path.to_string_lossy()})).is_some() {
            app.toast(tr("Profile photo updated"));
        }
    });
}

/// The account block in `r`.
pub(crate) fn block(app: &mut FigApp, ui: &mut Ui, t: &Tokens, r: Rect) {
    let server = app.session.prefs.publish_server.trim().to_string();
    let ctx = ui.ctx().clone();
    if server.is_empty() {
        let resp = ui.interact(r, Id::unique("home_account_setup"), Sense::click());
        a11y::named_button(&resp, tr("Set up online sharing"));
        if resp.hovered() {
            ui.painter().rect_filled(r, CornerRadius::same(6), t.hover);
        }
        super::focus_ring(ui, t, r, &resp, 6);
        icons::paint(ui.painter(), Rect::from_center_size(pos2(r.min.x + 18.0, r.center().y), vec2(16.0, 16.0)), Icon::Online, t.icon);
        ui.painter().text(pos2(r.min.x + 36.0, r.center().y), Align2::LEFT_CENTER, tr("Set up online sharing"), regular(12.0), t.text);
        if resp.clicked() {
            app.ui.preferences = true;
        }
        return;
    }
    let Some(me) = app.session.signed_in(&server).cloned() else {
        if app.session.waiting_for(SIGN_IN) {
            ui.painter().text(
                pos2(r.min.x + 8.0, r.min.y + 12.0),
                Align2::LEFT_CENTER,
                tr("Finish signing in in your browser…"),
                regular(11.0),
                t.text_secondary,
            );
            let cancel = Rect::from_min_size(pos2(r.min.x + 4.0, r.min.y + 22.0), vec2(80.0, 20.0));
            let resp = ui.interact(cancel, Id::unique("home_account_cancel"), Sense::click());
            a11y::named_button(&resp, tr("Cancel"));
            super::focus_ring(ui, t, cancel, &resp, 4);
            ui.painter().text(pos2(cancel.min.x + 4.0, cancel.center().y), Align2::LEFT_CENTER, tr("Cancel"), semibold(11.0), crate::theme::ACCENT);
            if resp.clicked() {
                app.cancel_background(SIGN_IN);
            }
            return;
        }
        // The call to sign in: a filled button the width of the sidebar.
        let button = Rect::from_center_size(r.center(), vec2(r.width(), 32.0));
        let hint = tr("Files you publish while signed in are yours on the server, on any computer you sign in on.");
        let resp = ui.interact(button, Id::unique("home_account_sign_in"), Sense::click()).on_hover_text(hint);
        a11y::named_button(&resp, tr("Sign in"));
        let fill = if resp.hovered() { t.accent_hover } else { t.accent };
        ui.painter().rect_filled(button, CornerRadius::same(6), fill);
        super::focus_ring(ui, t, button, &resp, 6);
        let galley = ui.painter().layout_no_wrap(tr("Sign in").to_string(), semibold(12.0), t.accent_on);
        let w = galley.size().x + 22.0;
        let x0 = button.center().x - w / 2.0;
        icons::paint(ui.painter(), Rect::from_min_size(pos2(x0, button.center().y - 8.0), vec2(16.0, 16.0)), Icon::People, t.accent_on);
        ui.painter().galley(pos2(x0 + 22.0, button.center().y - galley.size().y / 2.0), galley, t.accent_on);
        if resp.clicked() {
            app.run_background(
                &ctx,
                SIGN_IN,
                json!({"server": server}),
                Box::new(|app, _, v| {
                    let who = v["account"]["email"].as_str().unwrap_or_default().to_string();
                    app.toast(trf("Signed in as {who}", &[("who", &who)]));
                }),
            );
        }
        return;
    };
    // Signed in: you, and a menu.
    let name = if me.name.is_empty() { me.email.clone() } else { me.name.clone() };
    let label = trf("{name}, signed in to {server}", &[("name", &name), ("server", &host(&server))]);
    let resp = ui.interact(r, Id::unique("home_account_menu"), Sense::click()).on_hover_text(&me.email);
    a11y::menu_button(&resp, &label, a11y::menu_open(&resp));
    if resp.hovered() || a11y::menu_open(&resp) {
        ui.painter().rect_filled(r, CornerRadius::same(6), t.hover);
    }
    super::focus_ring(ui, t, r, &resp, 6);
    let c = pos2(r.min.x + 20.0, r.center().y);
    let photo = app.session.prefs.profile_photo.clone();
    avatar(ui, c, 14.0, &name, &me.email, &photo);
    // Signed in: a dot on the picture, ringed so it shows on any picture.
    let dot = c + vec2(10.0, 10.0);
    ui.painter().circle_filled(dot, 5.0, t.panel);
    ui.painter().circle_filled(dot, 3.5, t.success);
    let x = r.min.x + 42.0;
    let room = r.max.x - x - 24.0;
    let shown = widgets::elide_font(ui, &name, room, semibold(12.0));
    ui.painter().text(pos2(x, r.center().y - 8.0), Align2::LEFT_CENTER, shown, semibold(12.0), t.text);
    let line = trf("Signed in · {server}", &[("server", &host(&server))]);
    let line = widgets::elide_font(ui, &line, room, regular(11.0));
    ui.painter().text(pos2(x, r.center().y + 8.0), Align2::LEFT_CENTER, line, regular(11.0), t.text_secondary);
    icons::paint(ui.painter(), Rect::from_center_size(pos2(r.max.x - 12.0, r.center().y), vec2(14.0, 14.0)), Icon::Dots, t.icon_secondary);
    let mut pick = false;
    let mut clear = false;
    let mut orgs = false;
    let mut sign_out = false;
    crate::right::menu_popup(&resp).width(220.0).show(|ui| {
        ui.label(egui::RichText::new(&me.email).font(regular(11.0)).color(t.text_secondary));
        ui.add_space(4.0);
        let item = |ui: &mut Ui, l: &str| crate::right::menu_item(ui, l, "");
        if item(ui, if photo.is_empty() { tr("Add a profile photo…") } else { tr("Change profile photo…") }) {
            pick = true;
            ui.close();
        }
        if !photo.is_empty() && item(ui, tr("Remove profile photo")) {
            clear = true;
            ui.close();
        }
        if item(ui, tr("Organizations…")) {
            orgs = true;
            ui.close();
        }
        if item(ui, tr("Sign out")) {
            sign_out = true;
            ui.close();
        }
    });
    if pick {
        choose_photo(app);
    }
    if clear {
        app.run("account.setPhoto", json!({"clear": true}));
    }
    if orgs {
        crate::dialogs::orgs_ui::open_orgs(app, &ctx, &server);
    }
    if sign_out {
        app.run_background(&ctx, "account.signOut", json!({"server": server}), Box::new(|app, _, _| app.toast(tr("Signed out"))));
    }
}
