//! The Sign in window: how the server for online sharing signs people in (`account.methods`), then
//! either in the browser with its identity provider (`account.signIn`) or here with an email
//! address and a password (`account.signInPassword`, sent to the sign-in service the server names,
//! never to the server). A server that signs people in only in the browser skips the window.
//!
//! The password lives in this window's state only while it is open, and is cleared once sent. With
//! "Remember my password" ticked, the engine keeps it in the system's password store (Keychain,
//! Credential Manager, the Secret Service) after a sign-in that worked; the next time the window
//! fills in the user name and signs in with the kept password, which it never reads.

use egui::{Context, RichText};
use serde_json::{Value, json};

use crate::FigApp;
use crate::a11y;
use crate::i18n::{tr, trf};
use crate::theme::{Tokens, regular, semibold};

const METHODS: &str = "account.methods";
const SIGN_IN: &str = "account.signIn";
const SIGN_IN_PASSWORD: &str = "account.signInPassword";
const FORGET_PASSWORD: &str = "account.forgetPassword";

/// The window's state while it is open.
#[derive(Default)]
pub struct SignInUi {
    pub server: String,
    /// What `account.methods` answered (`None`: still asking).
    methods: Option<Value>,
    email: String,
    password: String,
    /// The password shows as typed (the eye button), not as dots.
    show_password: bool,
    /// Keep the password in the system's password store after signing in.
    remember: bool,
    /// The user name whose password the store keeps for this server (sign in without typing it).
    saved_for: Option<String>,
    /// The last sign-in used the kept password.
    used_saved: bool,
    /// The keyboard was brought into the form (once, when it first shows).
    focused: bool,
    /// The last error shown when the sign-in was sent, to tell a new one apart.
    error_before: Option<String>,
    sent: bool,
}

impl SignInUi {
    /// The kept password applies: its user name is the one in the field and nothing was typed.
    fn using_saved(&self) -> bool {
        self.password.is_empty() && self.saved_for.as_deref().is_some_and(|l| l == self.email.trim())
    }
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
        let mut ui = SignInUi { server: server.to_string(), ..Default::default() };
        ui.take(methods);
        ui
    }

    /// The server's answer: the form, filled in with the user name kept for it.
    fn take(&mut self, v: Value) {
        if let Some(login) = v["remembered"]["login"].as_str() {
            self.email = login.to_string();
            self.remember = true;
            if v["remembered"]["password"].as_bool() == Some(true) {
                self.saved_for = Some(login.to_string());
            }
        }
        self.methods = Some(v);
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
    state.take(v);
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
    state.used_saved = state.using_saved();
    // No password: the engine signs in with the one the store keeps for this user name.
    let params = json!({"server": state.server, "login": state.email.trim(), "password": state.password, "remember": state.remember});
    // Kept only until sent: the command carries it to the sign-in service.
    state.password.clear();
    state.show_password = false;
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
            if let Some(why) = v["notRemembered"].as_str() {
                app.toast(trf("Your password wasn't saved: {why}", &[("why", &why)]));
            }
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
    let mut forget = false;
    let Some(state) = app.ui.sign_in.as_mut() else { return };
    super::window(tr("Sign in"), ctx).open(&mut open).show(ctx, |ui| {
        ui.set_width(320.0);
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
        let w = ui.available_width();
        ui.label(RichText::new(tr("User name")).font(semibold(11.0)));
        let user_id = egui::Id::unique("sign_in_email");
        if let Some(v) = crate::widgets::text_field_named(ui, user_id, &state.email, w, tr("User name")) {
            state.email = v;
        }
        // The window takes the keyboard when the form shows, so Tab walks its fields, not the
        // screen behind it.
        if !state.focused {
            state.focused = true;
            ui.memory_mut(|m| m.request_focus(user_id.with("click")));
        }
        ui.add_space(2.0);
        crate::widgets::label(ui, tr("Invited by email? Your user name is that address."), t.text_secondary);
        ui.add_space(10.0);
        ui.label(RichText::new(tr("Password")).font(semibold(11.0)));
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let saved = state.using_saved();
        let placeholder = if saved { tr("Saved on this computer") } else { "" };
        let (typed, eye) = crate::widgets::password_field(
            ui,
            egui::Id::unique("sign_in_password"),
            &state.password,
            w,
            tr("Password"),
            placeholder,
            state.show_password,
        );
        if eye {
            state.show_password = !state.show_password;
        }
        if let Some(v) = typed {
            state.password = v;
            // Enter in the password field signs in.
            submit = enter && !state.email.trim().is_empty() && (!state.password.is_empty() || state.using_saved());
        }
        // The browser has no password store of the system's to keep it in: nothing is offered.
        if !cfg!(target_arch = "wasm32") {
            ui.add_space(8.0);
            let label = tr("Remember my password on this computer");
            if crate::widgets::checkbox(ui, state.remember, label) {
                state.remember = !state.remember;
            }
            crate::widgets::label(ui, store_note(), t.text_secondary);
        }
        if state.sent && !waiting && last_error.is_some() && last_error != state.error_before {
            let why = last_error.clone().unwrap_or_default();
            ui.add_space(6.0);
            let r = ui.label(RichText::new(&why).font(regular(11.0)).color(t.danger));
            a11y::status(&r, &why, tr("Sign-in failed"));
            // The kept password no longer works: ask for it.
            if state.used_saved {
                state.saved_for = None;
                state.used_saved = false;
            }
        }
        ui.add_space(12.0);
        let ready = !state.email.trim().is_empty() && (!state.password.is_empty() || state.using_saved()) && !waiting;
        if crate::widgets::wide_button(ui, tr("Sign in"), true, ready).clicked() {
            submit = true;
        }
        if waiting {
            ui.add_space(4.0);
            let r = ui.label(RichText::new(tr("Signing in…")).font(regular(11.0)).color(t.text_secondary));
            a11y::status(&r, tr("Signing in…"), "");
        }
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if let Some(url) = m["choosePassword"].as_str() {
                let label = tr("First time? Choose your password");
                let resp = ui.add(egui::Button::new(RichText::new(label).font(regular(11.0)).color(t.accent_text)).frame(false));
                a11y::link(&resp, label);
                if resp.on_hover_text(url).clicked() {
                    choose = Some(url.to_string());
                }
            }
            if state.saved_for.is_some() {
                let label = tr("Forget saved password");
                let resp = ui.add(egui::Button::new(RichText::new(label).font(regular(11.0)).color(t.accent_text)).frame(false));
                a11y::button(&resp, label);
                if resp.clicked() {
                    forget = true;
                }
            }
        });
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
    if forget {
        app.run(FORGET_PASSWORD, json!({"server": server}));
        if let Some(state) = app.ui.sign_in.as_mut() {
            state.saved_for = None;
            state.remember = false;
        }
        app.toast(tr("The saved password was removed from this computer."));
    }
    if submit && !waiting {
        send(app, ctx);
    }
}

/// Where a remembered password is kept, in this system's words.
fn store_note() -> &'static str {
    if cfg!(target_os = "macos") {
        tr("Kept in your Keychain, not in Kligma's files.")
    } else if cfg!(windows) {
        tr("Kept in Windows Credential Manager, not in Kligma's files.")
    } else {
        tr("Kept in your system's keyring, not in Kligma's files.")
    }
}
