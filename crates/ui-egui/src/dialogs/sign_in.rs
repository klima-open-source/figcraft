//! The Sign in window: how the server for online sharing signs people in (`account.methods`), then
//! either in the browser with its identity provider (`account.signIn`) or here with an email
//! address and a password (`account.signInPassword`, sent to the sign-in service the server names,
//! never to the server). A server that signs people in only in the browser skips the window.
//!
//! The password lives in this window's state only while it is open, and is cleared once sent.

use egui::{Context, RichText};
use serde_json::{Value, json};

use crate::FigApp;
use crate::a11y;
use crate::i18n::{tr, trf};
use crate::theme::{Tokens, regular, semibold};

const METHODS: &str = "account.methods";
const SIGN_IN: &str = "account.signIn";
const SIGN_IN_PASSWORD: &str = "account.signInPassword";

/// The window's state while it is open.
#[derive(Default)]
pub struct SignInUi {
    pub server: String,
    /// What `account.methods` answered (`None`: still asking).
    methods: Option<Value>,
    email: String,
    password: String,
    /// The last error shown when the sign-in was sent, to tell a new one apart.
    error_before: Option<String>,
    sent: bool,
}

impl std::fmt::Debug for SignInUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignInUi").field("server", &self.server).finish_non_exhaustive()
    }
}

/// Sign in to `server`: ask it how, then open the window (or the browser, when that's its only way).
impl SignInUi {
    /// The window for `server` once it answered how it signs people in (tests: no server to ask).
    #[cfg(test)]
    pub(crate) fn answered(server: &str, methods: Value) -> SignInUi {
        SignInUi { server: server.to_string(), methods: Some(methods), ..Default::default() }
    }
}

pub(crate) fn open(app: &mut FigApp, ctx: &Context, server: &str) {
    app.ui.sign_in = Some(SignInUi { server: server.to_string(), ..Default::default() });
    app.run_background(ctx, METHODS, json!({"server": server}), Box::new(asked));
}

/// The server's answer to how it signs people in.
fn asked(app: &mut FigApp, ctx: &Context, v: Value) {
    let Some(state) = app.ui.sign_in.as_mut() else { return };
    let password = v["password"].as_bool() == Some(true);
    let provider = v["provider"].as_bool() == Some(true);
    if provider && !password {
        // Only in the browser: as before, without the window.
        let server = state.server.clone();
        app.ui.sign_in = None;
        browser(app, ctx, &server);
        return;
    }
    state.methods = Some(v);
}

/// Sign in to `server` in the browser.
pub(crate) fn browser(app: &mut FigApp, ctx: &Context, server: &str) {
    app.run_background(
        ctx,
        SIGN_IN,
        json!({"server": server}),
        Box::new(|app, _, v| {
            let who = v["account"]["email"].as_str().unwrap_or_default().to_string();
            app.toast(trf("Signed in as {who}", &[("who", &who)]));
        }),
    );
}

/// Send the email address and password.
fn send(app: &mut FigApp, ctx: &Context) {
    let Some(state) = app.ui.sign_in.as_mut() else { return };
    let params = json!({"server": state.server, "login": state.email.trim(), "password": state.password});
    // Kept only until sent: the command carries it to the sign-in service.
    state.password.clear();
    state.sent = true;
    state.error_before = app.ui.last_error.clone();
    app.run_background(
        ctx,
        SIGN_IN_PASSWORD,
        params,
        Box::new(|app, _, v| {
            app.ui.sign_in = None;
            let who = v["account"]["email"].as_str().unwrap_or_default().to_string();
            app.toast(trf("Signed in as {who}", &[("who", &who)]));
        }),
    );
}

/// The window, while it is open.
pub(crate) fn dialog(app: &mut FigApp, ctx: &Context) {
    if app.ui.sign_in.is_none() {
        return;
    }
    let t = Tokens::get(ctx);
    let waiting = app.session.waiting_for(SIGN_IN_PASSWORD);
    let asking = app.session.waiting_for(METHODS);
    let last_error = app.ui.last_error.clone();
    let mut open = true;
    let mut submit = false;
    let mut use_browser = false;
    let mut choose: Option<String> = None;
    let Some(state) = app.ui.sign_in.as_mut() else { return };
    super::window(tr("Sign in"), ctx).open(&mut open).show(ctx, |ui| {
        ui.set_width(340.0);
        let host = state.server.split("://").nth(1).unwrap_or(&state.server).trim_end_matches('/').to_string();
        crate::widgets::label(ui, &trf("To {server}", &[("server", &host)]), t.text_secondary);
        ui.add_space(8.0);
        let Some(m) = state.methods.clone() else {
            let line = if asking {
                tr("Asking the server how to sign in…")
            } else {
                tr("The server didn't say how to sign in. Close this window and try again.")
            };
            let r = ui.label(RichText::new(line).font(regular(11.0)).color(t.text_secondary));
            a11y::status(&r, line, "");
            return;
        };
        if m["provider"].as_bool() == Some(true) {
            let issuer = m["issuer"].as_str().unwrap_or_default();
            let at = issuer.split("://").nth(1).unwrap_or(issuer).trim_end_matches('/');
            let label = trf("Continue in the browser ({host})", &[("host", &at)]);
            if crate::widgets::button(ui, &label, false, !waiting).on_hover_text(tr("Signs you in on your organization's sign-in page.")).clicked() {
                use_browser = true;
            }
            ui.add_space(10.0);
            crate::widgets::label(ui, tr("Or sign in with your user name and password:"), t.text_secondary);
            ui.add_space(4.0);
        }
        ui.label(RichText::new(tr("User name")).font(semibold(11.0)));
        if let Some(v) = crate::widgets::text_field_named(ui, egui::Id::unique("sign_in_email"), &state.email, 320.0, tr("User name")) {
            state.email = v;
        }
        crate::widgets::label(ui, tr("Invited by email? Your user name is that address."), t.text_secondary);
        ui.add_space(4.0);
        ui.label(RichText::new(tr("Password")).font(semibold(11.0)));
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if let Some(v) = crate::widgets::secret_field_named(ui, egui::Id::unique("sign_in_password"), &state.password, 320.0, tr("Password")) {
            state.password = v;
            // Enter in the password field signs in.
            submit = enter && !state.email.trim().is_empty() && !state.password.is_empty();
        }
        ui.add_space(8.0);
        let ready = !state.email.trim().is_empty() && !state.password.is_empty() && !waiting;
        ui.horizontal(|ui| {
            if crate::widgets::button(ui, tr("Sign in"), true, ready).clicked() {
                submit = true;
            }
            if waiting {
                let r = ui.label(RichText::new(tr("Signing in…")).font(regular(11.0)).color(t.text_secondary));
                a11y::status(&r, tr("Signing in…"), "");
            }
        });
        if state.sent && !waiting && last_error.is_some() && last_error != state.error_before {
            let why = last_error.clone().unwrap_or_default();
            ui.add_space(4.0);
            let r = ui.label(RichText::new(&why).font(regular(11.0)).color(t.danger));
            a11y::status(&r, &why, tr("Sign-in failed"));
        }
        if let Some(url) = m["choosePassword"].as_str() {
            ui.add_space(8.0);
            let label = tr("First time? Choose your password");
            let resp = ui.add(egui::Button::new(RichText::new(label).font(regular(11.0)).color(t.accent_text)).frame(false));
            a11y::link(&resp, label);
            if resp.on_hover_text(url).clicked() {
                choose = Some(url.to_string());
            }
        }
    });
    let server = state.server.clone();
    if let Some(url) = choose {
        ctx.open_url(egui::OpenUrl::new_tab(url));
    }
    if !open {
        app.cancel_background(SIGN_IN_PASSWORD);
        app.cancel_background(METHODS);
        app.ui.sign_in = None;
        return;
    }
    if use_browser {
        app.ui.sign_in = None;
        browser(app, ctx, &server);
        return;
    }
    if submit && !waiting {
        send(app, ctx);
    }
}
