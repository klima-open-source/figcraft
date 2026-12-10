//! The emails the server sends people, when the operator gives it a mail server (`mail_smtp`): an
//! invitation to an organization, and a file shared with them. They tell the person what happened
//! and to sign in with that address; nothing in them lets anyone in (access comes from signing in).
//!
//! Sending never holds up a request: a mail is queued for a thread of its own, which hands it to
//! the SMTP server. A queue that is full, or an account that sent too many lately, drops the mail
//! (logged); the invitation or the share stands either way.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

use figcraft_collab::message::{Access, Account, Role};

/// Mails one account may have sent in the last hour.
pub const PER_ACCOUNT_HOUR: usize = 30;
/// Mails waiting for the SMTP server, everyone together.
const QUEUE: usize = 256;
const HOUR: Duration = Duration::from_secs(3600);

/// The default wording, in English; the operator words them their own way with the `mail_*`
/// settings (placeholders in braces: [`Notice::fill`]).
pub const INVITE_SUBJECT: &str = "{by} invited you to {org} on Kligma";
pub const INVITE_BODY: &str =
    "{by} ({by_email}) invited you to the organization {org} on Kligma.\n\nTo join it, open Kligma and sign in with {email}.{password_note}{app}";
pub const SHARE_SUBJECT: &str = "{by} shared \"{file}\" with you";
pub const SHARE_BODY: &str = "{by} ({by_email}) shared the file \"{file}\" with you on Kligma.\n\nTo open it, open Kligma, sign in with {email} and look under Shared with you.{password_note}{app}";
/// What `{password_note}` says to someone outside the workspace domains when the server makes
/// accounts (`{password_link}` is where they choose their password).
pub const PASSWORD_NOTE: &str = "\n\nFirst time? Choose your password at {password_link} (enter {email} there and follow the link it mails you), then sign in to Kligma with your email address and that password.";

/// What the operator set (checked by [`crate::config::Config::mail`]).
#[derive(Clone, Debug, PartialEq)]
pub struct MailConfig {
    /// `smtps://host:465`, or `smtp://host:587?tls=required` (STARTTLS).
    pub smtp: String,
    pub user: String,
    pub password: String,
    /// The sender, `Kligma <kligma@example.com>`.
    pub from: String,
    /// Where people get the app, added to every mail when set.
    pub app_url: String,
    pub invite_subject: String,
    pub invite_body: String,
    pub share_subject: String,
    pub share_body: String,
    /// Where people outside the workspace domains choose their password, when the server makes
    /// them accounts (`{password_link}`); empty: it doesn't, and `{password_note}` is empty.
    pub password_link: String,
    /// Domains whose people sign in another way: their mails have no `{password_note}`.
    pub workspace_domains: Vec<String>,
}

/// What a mail tells someone.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// They were invited to the organization named `org`.
    Invite { org: String, role: Role },
    /// The file named `file` was shared with them.
    Share { file: String, access: Access },
}

/// One mail, ready to send.
#[derive(Clone, Debug, PartialEq)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub body: String,
}

/// Where mails go: the SMTP server, or a list in tests.
pub trait Outbox: Send {
    fn send(&mut self, from: &str, mail: &Mail) -> Result<(), String>;
}

/// Queues mails and sends them on a thread of its own.
pub struct Mailer {
    cfg: MailConfig,
    queue: SyncSender<Mail>,
    /// When each account's recent mails were queued.
    sent: HashMap<String, VecDeque<Instant>>,
}

impl Mailer {
    /// Send through the SMTP server `cfg` names.
    pub fn start(cfg: MailConfig) -> Result<Mailer, String> {
        let outbox = Smtp::new(&cfg)?;
        Ok(Self::with_outbox(cfg, Box::new(outbox)))
    }

    /// Send through `outbox`.
    pub fn with_outbox(cfg: MailConfig, mut outbox: Box<dyn Outbox>) -> Mailer {
        let (queue, mails) = sync_channel::<Mail>(QUEUE);
        let from = cfg.from.clone();
        let spawned = std::thread::Builder::new().name("mail".into()).spawn(move || {
            for mail in mails {
                match outbox.send(&from, &mail) {
                    Ok(()) => log::info!("event=mail_sent to_domain={}", domain(&mail.to)),
                    Err(e) => log::warn!("event=mail_failed to_domain={} reason={e:?}", domain(&mail.to)),
                }
            }
        });
        if let Err(e) = spawned {
            // The queue's receiver is gone with the closure: every mail is then dropped, and said so.
            log::warn!("mail: can't start the thread that sends mails ({e}); no mails will be sent");
        }
        Mailer { cfg, queue, sent: HashMap::new() }
    }

    /// Tell `to` about `notice`, from `by`, at `now`. Never waits: a mail that can't be queued is
    /// dropped and logged.
    pub fn notify(&mut self, by: &Account, to: &str, notice: &Notice, now: Instant) {
        let recent = self.sent.entry(by.id.clone()).or_default();
        while recent.front().is_some_and(|t| now.duration_since(*t) >= HOUR) {
            recent.pop_front();
        }
        if recent.len() >= PER_ACCOUNT_HOUR {
            log::info!("event=mail_dropped account={} reason=too_many", by.id);
            return;
        }
        let mail = notice.mail(&self.cfg, by, to);
        match self.queue.try_send(mail) {
            Ok(()) => recent.push_back(now),
            Err(TrySendError::Full(_)) => log::warn!("event=mail_dropped account={} reason=queue_full", by.id),
            Err(TrySendError::Disconnected(_)) => log::warn!("event=mail_dropped account={} reason=no_sender", by.id),
        }
    }
}

impl Notice {
    /// The mail telling `to` about this, from `by`, in the operator's wording.
    pub fn mail(&self, cfg: &MailConfig, by: &Account, to: &str) -> Mail {
        let (subject, body) = match self {
            Notice::Invite { .. } => (&cfg.invite_subject, &cfg.invite_body),
            Notice::Share { .. } => (&cfg.share_subject, &cfg.share_body),
        };
        let subject = self.fill(subject, by, to, "", "");
        let app = if cfg.app_url.is_empty() { String::new() } else { format!("\n\n{}", cfg.app_url) };
        // A subject is one line whatever the names in it hold.
        let subject: String = subject.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let domain = to.rsplit_once('@').map_or("", |(_, d)| d).to_ascii_lowercase();
        let outside = !cfg.password_link.is_empty() && !cfg.workspace_domains.contains(&domain);
        let note = if outside { PASSWORD_NOTE } else { "" };
        let body = self.fill(&body.replace("{password_note}", note), by, to, &app, &cfg.password_link);
        Mail { to: to.to_string(), subject, body }
    }

    /// `text` with its placeholders filled: `{by}` and `{by_email}` (who did it), `{email}` (the
    /// address the mail goes to), `{org}` and `{role}` (an invitation), `{file}` and `{access}` (a
    /// share: `edit`, `comment` or `view`), `{app}` (a blank line and `mail_app_url`, or nothing),
    /// `{password_link}` (where people choose their password, when the server makes accounts).
    /// `{password_note}` is said before ([`PASSWORD_NOTE`] to people outside the workspace domains).
    fn fill(&self, text: &str, by: &Account, to: &str, app: &str, password_link: &str) -> String {
        let (org, role, file, access) = match self {
            Notice::Invite { org, role } => (plain(org), role.id(), String::new(), ""),
            Notice::Share { file, access } => (String::new(), "", plain(file), access.id()),
        };
        let name = if by.name.trim().is_empty() { &by.email } else { &by.name };
        text.replace("{by_email}", &plain(&by.email))
            .replace("{by}", &plain(name))
            .replace("{email}", &plain(to))
            .replace("{org}", &org)
            .replace("{role}", role)
            .replace("{file}", &file)
            .replace("{access}", access)
            .replace("{password_link}", password_link)
            .replace("{password_note}", "")
            .replace("{app}", app)
    }
}

/// A name as a mail shows it: one line, at most 120 characters.
fn plain(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(120).collect()
}

/// The part of an address after `@`, which is all the logs name.
fn domain(email: &str) -> &str {
    email.rsplit_once('@').map_or("?", |(_, d)| d)
}

/// The SMTP server.
struct Smtp {
    transport: lettre::SmtpTransport,
}

impl Smtp {
    fn new(cfg: &MailConfig) -> Result<Smtp, String> {
        let mut b = lettre::SmtpTransport::from_url(cfg.smtp.trim()).map_err(|e| format!("`mail_smtp`: {e}"))?.timeout(Some(Duration::from_secs(30)));
        if !cfg.user.is_empty() {
            b = b.credentials(lettre::transport::smtp::authentication::Credentials::new(cfg.user.clone(), cfg.password.clone()));
        }
        Ok(Smtp { transport: b.build() })
    }
}

impl Outbox for Smtp {
    fn send(&mut self, from: &str, mail: &Mail) -> Result<(), String> {
        use lettre::Transport;
        use lettre::message::header::ContentType;
        let msg = lettre::Message::builder()
            .from(from.parse().map_err(|e| format!("`mail_from`: {e}"))?)
            .to(mail.to.parse().map_err(|e| format!("the address: {e}"))?)
            .subject(mail.subject.clone())
            .header(ContentType::TEXT_PLAIN)
            .body(mail.body.clone())
            .map_err(|e| e.to_string())?;
        self.transport.send(&msg).map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Whether `url` is an SMTP address the server sends through: `smtps://`, or `smtp://` with
/// `tls=required` (STARTTLS), so the password never travels in the clear; plain `smtp://` only to
/// this machine (a relay of its own).
pub fn check_smtp(url: &str) -> Result<(), String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("smtps://")
        .or_else(|| url.strip_prefix("smtp://"))
        .ok_or("`mail_smtp` is smtps://host:465 or smtp://host:587?tls=required")?;
    let host = rest.split(['/', '?']).next().unwrap_or_default();
    if host.contains('@') {
        return Err("`mail_smtp` names no user or password: set `mail_user` and `mail_password`".into());
    }
    let host_only = host.rsplit_once(':').map_or(host, |(h, _)| h);
    let local = matches!(host_only, "localhost" | "127.0.0.1" | "[::1]");
    if url.starts_with("smtp://") && !url.contains("tls=required") && !local {
        return Err("`mail_smtp` must use TLS: smtps://host:465, or smtp://host:587?tls=required".into());
    }
    lettre::SmtpTransport::from_url(url).map(|_| ()).map_err(|e| format!("`mail_smtp`: {e}"))
}

/// Whether `from` is a sender address (`Name <address>` or the address alone).
pub fn check_from(from: &str) -> Result<(), String> {
    from.trim()
        .parse::<lettre::message::Mailbox>()
        .map(|_| ())
        .map_err(|e| format!("`mail_from` must be an address like Kligma <kligma@example.com> ({e})"))
}
