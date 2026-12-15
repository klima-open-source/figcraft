//! `figcraft-server`: FigCraft's standalone collaboration server (milestone M9, step 5 of
//! `docs/collab-protocol.md`; running it: `docs/server.md`).
//!
//! It keeps many files in a data directory ([`store`]), each with share links that let people
//! edit or only view, and serves their live sessions through the same hub the desktop app hosts
//! with ([`figcraft_collab_net::hub`]). Files persist as a snapshot plus an append-only log of what
//! changed ([`disk`]), compacted into a new snapshot from time to time, so a restart loses nothing
//! that was confirmed and clients resume where they were. There are no user accounts yet: share
//! links are the access, and the server key manages files.

pub mod abuse;
pub mod accounts;
pub mod cli;
pub mod codes;
pub mod config;
pub mod dashboard;
pub mod directory;
pub mod disk;
pub mod mail;
pub mod password;
pub mod provision;
pub mod remote_mcp;
pub mod store;

use std::net::{SocketAddr, TcpListener};

use figcraft_collab_net::hub::Hosting;

use crate::config::Config;
use crate::store::Store;

/// A running server. Dropping it stops it: open files are saved, everyone is told the server is
/// restarting (their apps reconnect once it is back).
pub struct Running {
    hosting: Hosting,
    dashboard: Option<SocketAddr>,
    remote_mcp: Option<SocketAddr>,
}

impl Running {
    /// Where it listens.
    pub fn addr(&self) -> SocketAddr {
        self.hosting.addr()
    }

    /// Where the admin dashboard listens, when it is on.
    pub fn dashboard_addr(&self) -> Option<SocketAddr> {
        self.dashboard
    }

    /// Where the remote MCP server listens, when it is on.
    pub fn remote_mcp_addr(&self) -> Option<SocketAddr> {
        self.remote_mcp
    }

    /// Open connections.
    pub fn connections(&self) -> usize {
        self.hosting.connections()
    }

    /// Bytes waiting to be sent to clients, all connections together.
    pub fn queued_bytes(&self) -> usize {
        self.hosting.queued_bytes()
    }

    /// Blocks of addresses the server keeps counters for (see [`Hosting::blocks_remembered`]).
    pub fn blocks_remembered(&self) -> usize {
        self.hosting.blocks_remembered()
    }

    /// Stop (see the type's docs).
    pub fn stop(&mut self) {
        self.hosting.stop();
    }
}

/// Start serving `cfg.data` on `cfg.listen`. Files that can't be read are skipped and logged.
pub fn start(cfg: &Config) -> Result<Running, String> {
    cfg.check()?;
    start_with(cfg, cfg.accounts()?.map(accounts::Verifier::start))
}

/// [`start`], checking sign-ins with `accounts` (its keys fetched from the provider, or given).
pub fn start_with(cfg: &Config, accounts: Option<accounts::Verifier>) -> Result<Running, String> {
    cfg.check()?;
    let mailer = cfg.mail()?.map(mail::Mailer::start).transpose()?;
    start_with_mail(cfg, accounts, mailer)
}

/// [`start_with`], sending mails with `mailer` (`None`: none).
pub fn start_with_mail(cfg: &Config, accounts: Option<accounts::Verifier>, mailer: Option<mail::Mailer>) -> Result<Running, String> {
    cfg.check()?;
    let provisioner = cfg.provision()?.map(|p| provision::Provisioner::start(p, None));
    start_full(cfg, accounts, mailer, provisioner)
}

/// [`start_with_mail`], making accounts for people invited from outside with `provisioner`.
pub fn start_full(
    cfg: &Config,
    accounts: Option<accounts::Verifier>,
    mailer: Option<mail::Mailer>,
    provisioner: Option<provision::Provisioner>,
) -> Result<Running, String> {
    cfg.check()?;
    let mut store = Store::open(&cfg.data, cfg.store())?;
    let checks_provider = accounts.is_some();
    if let Some(v) = accounts {
        log::info!("accounts: people sign in with {} (tokens for {})", v.config().issuer, v.config().resource);
        store.set_accounts(v);
    }
    if let Some(p) = cfg.password()? {
        log::info!("accounts: people sign in with an email address and a password at {}", p.base);
        store.set_password(password::PasswordVerifier::new(p));
    }
    let provider = cfg.provider_sign_in()?.unwrap_or(checks_provider);
    store.set_provider_sign_in(provider);
    if !provider && checks_provider {
        log::info!("accounts: the app is told to sign in only with an email address and a password (accounts_sign_in)");
    }
    if let Some(p) = provisioner {
        log::info!("accounts: people invited from outside {} get an account at {}", p.config().workspace_domains.join(", "), p.config().base);
        store.set_provisioner(p);
    }
    if let Some(m) = mailer {
        log::info!("mail: invitations and shares are mailed through {}", cfg.mail_smtp.trim());
        store.set_mailer(m);
    }
    for p in store.problems() {
        log::warn!("{p}");
    }
    for w in cfg.warnings() {
        log::warn!("{w}");
    }
    let files = store.len();
    let addr = cfg.addr()?;
    let listener = TcpListener::bind(addr).map_err(|e| format!("can't listen on {addr}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    cli::write_running(&cfg.data, addr)?;
    let public = cli::public_endpoint(cfg, addr)?;
    let hosting = Hosting::serve(listener, store, cfg.net()).map_err(|e| format!("can't start serving: {e}"))?;
    log::info!(
        "figcraft-server {}: {files} file{} in {}; listening on {addr}; links name {}",
        env!("CARGO_PKG_VERSION"),
        if files == 1 { "" } else { "s" },
        cfg.data.display(),
        public.url()
    );
    if addr.ip().is_loopback() && cfg.public_url.is_none() {
        log::info!("only this machine can connect: listen on 0.0.0.0:{} (or behind a reverse proxy) to share", addr.port());
    }
    // The dashboard and the remote MCP server ask the hub as the person signed in, over this machine.
    let hub = match addr.ip() {
        std::net::IpAddr::V4(ip) if ip.is_unspecified() => SocketAddr::from(([127, 0, 0, 1], addr.port())),
        std::net::IpAddr::V6(ip) if ip.is_unspecified() => SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, addr.port())),
        _ => addr,
    };
    let dashboard = match cfg.dashboard()? {
        Some((listen, url)) => {
            let accounts = cfg.accounts()?;
            let settings = dashboard::Settings {
                url: url.clone(),
                issuer: accounts.as_ref().map(|a| a.issuer.clone()).unwrap_or_default(),
                resource: accounts.map(|a| a.resource).unwrap_or_default(),
                password: cfg.password()?.map(|p| p.base),
                hub: figcraft_collab_net::Endpoint { host: hub.to_string(), path: "/".into(), secure: false, cert: None },
                limits: cfg.net(),
                data: cfg.data.clone(),
            };
            let listener = TcpListener::bind(listen).map_err(|e| format!("the admin dashboard can't listen on {listen}: {e}"))?;
            let at = dashboard::Dashboard::new(settings).serve(listener)?;
            log::info!("admin dashboard: listening on {at} for {url}");
            Some(at)
        }
        None => None,
    };
    let remote_mcp = match cfg.remote_mcp()? {
        Some((listen, url)) => {
            let settings = remote_mcp::Settings {
                url: url.clone(),
                password: cfg.password()?.map(|p| p.base).unwrap_or_default(),
                hub: remote_mcp::session::Hub {
                    endpoint: figcraft_collab_net::Endpoint { host: hub.to_string(), path: "/".into(), secure: false, cert: None },
                    limits: cfg.net(),
                },
                data: cfg.data.clone(),
                max_sessions: cfg.mcp_max_sessions,
                proxy: cfg.proxy()?,
            };
            let listener = TcpListener::bind(listen).map_err(|e| format!("the remote MCP server can't listen on {listen}: {e}"))?;
            let at = remote_mcp::RemoteMcp::new(settings).serve(listener)?;
            log::info!("remote mcp: listening on {at} for {url}");
            Some(at)
        }
        None => None,
    };
    Ok(Running { hosting, dashboard, remote_mcp })
}

#[cfg(test)]
mod accounts_tests;
#[cfg(test)]
mod admin_budget_tests;
#[cfg(test)]
mod background_tests;
#[cfg(test)]
mod cli_tests;
#[cfg(test)]
mod codes_tests;
#[cfg(test)]
mod comment_link_tests;
#[cfg(test)]
mod dashboard_tests;
#[cfg(test)]
mod directory_tests;
#[cfg(test)]
mod download_burst_tests;
#[cfg(test)]
mod dst_crash_tests;
#[cfg(test)]
mod embed_tests;
#[cfg(test)]
mod hardening_tests;
#[cfg(test)]
mod idle_io_tests;
#[cfg(test)]
mod library_actions_tests;
#[cfg(test)]
mod library_assets_tests;
#[cfg(test)]
mod library_detach_tests;
#[cfg(test)]
mod library_modes_tests;
#[cfg(test)]
mod library_notice_tests;
#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod mail_tests;
#[cfg(test)]
mod online_first_tests;
#[cfg(test)]
mod org_design_tests;
#[cfg(test)]
mod orgs_tests;
#[cfg(test)]
mod owned_tests;
#[cfg(test)]
mod password_tests;
#[cfg(test)]
mod plugin_team_library_tests;
#[cfg(test)]
mod projects_tests;
#[cfg(test)]
mod public_tests;
#[cfg(test)]
mod remote_mcp_tests;
#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod sharing_tests;
#[cfg(test)]
mod sign_in_tests;
#[cfg(test)]
mod skills_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod team_library_tests;
#[cfg(test)]
mod team_publish_tests;
#[cfg(test)]
mod team_tests;
#[cfg(test)]
mod teams_tests;
#[cfg(test)]
mod test_util;
