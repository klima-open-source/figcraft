//! The team list of the server in Preferences (milestone M9): the files shared from it now, which
//! everyone who reaches the server may open, when its operator turned the list on (`team_files`).
//! `collab.files {refresh: true}` asks for it beside your own files, and Home ▸ Online shows it.
//!
//! A file of the list opens by its team list link, `figcraft://join?server=…&file=…&team=1`: the
//! server hands out the file's team link while the file is shared, so the link carries no secret
//! and can go anywhere people who reach the server read (a ticket, a chat). With the address the
//! server gives for its browser build, the same file opens in a browser: `<web>#join=<link>`.

use figcraft_collab::message::{Access, Admin, AdminReply, MAX_TEAM};
use serde_json::{Value, json};

use crate::live::{NetReply, NetRequest};
use crate::online::{plain_server, same_server, server_host};
use crate::{Result, Session};

/// A file of a team list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamFile {
    /// Its id on the server, and its name there.
    pub file: String,
    pub name: String,
    /// When it last changed (seconds since 1970) and how many people are in it now.
    pub updated: u64,
    pub people: u32,
    /// What its team link lets people do.
    pub access: Access,
}

/// What a server said about its team list at the last refresh (this run only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TeamList {
    /// The files shared now, most recently changed first, and where the server's browser build is
    /// (empty: it didn't say).
    Files { web: String, files: Vec<TeamFile> },
    /// The server keeps no team list (or is older than team lists).
    None,
    /// It couldn't be reached, or refused (why).
    Offline(String),
}

/// The team list of the server at `server`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Team {
    pub server: String,
    pub list: TeamList,
}

/// The link that opens `file` of the team list on `server` (no secret in it).
pub fn team_link(server: &str, file: &str) -> String {
    format!("figcraft://join?server={}&file={file}&team=1", plain_server(server))
}

/// The same file in the server's browser build at `web`: the link rides in the address's fragment,
/// which the browser never sends to the web server.
pub fn web_link(web: &str, server: &str, file: &str) -> String {
    format!("{web}#join={}", escaped(&team_link(server, file)))
}

/// The link that opens file `file` on `server` for whoever follows it, as their account there (an
/// organization's file, or one shared with people): it carries no secret, and the server lets in
/// only people with access, each for what they may do with it.
pub fn account_link(server: &str, file: &str) -> String {
    format!("figcraft://join?server={}&file={file}&account=1", plain_server(server))
}

/// The server and file an [`account_link`] opens; `None` for any other link.
pub fn account_link_target(link: &str) -> Option<(String, String)> {
    use crate::org_design::link_query;
    let link = link.trim();
    if !link.to_ascii_lowercase().starts_with("figcraft://join?") || link_query(link, "account") != Some("1") || link_query(link, "token").is_some() {
        return None;
    }
    let server = plain_server(link_query(link, "server")?);
    let file = link_query(link, "file").filter(|f| valid_id(f))?;
    (!server.is_empty()).then(|| (server, file.to_string()))
}

/// `sharing.link`: the link to give for a file on a server (its [`account_link`]) and, when the
/// server names its browser build, the address that opens it in the browser.
pub(crate) fn file_link(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "sharing.link";
    let file = crate::params::req_string(CMD, p, "file")?.trim().to_string();
    if !valid_id(&file) {
        return Err(crate::bad(CMD, "`file` must be a file id"));
    }
    let server = crate::account::server_param(CMD, s, p)?;
    browser_link(s, &json!({"link": account_link(&server, &file)}))
}

/// The link inside `typed` when it is a browser link to a shared file, `<web>#join=<link,
/// escaped>` as [`web_link`] and `collab.browserLink` make them: pasted into the app, it joins as
/// the link itself does. `None` for anything else.
pub fn from_browser_link(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let scheme = typed.split_once("://")?.0.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let (_, fragment) = typed.split_once('#')?;
    // `join` takes the rest of the fragment, as the browser build reads it.
    let start = if fragment.starts_with("join=") { 0 } else { fragment.find("&join=")? + 1 };
    unescaped(fragment.get(start + "join=".len()..)?).filter(|link| !link.trim().is_empty())
}

/// `collab.browserLink`: the address that opens a server's invite link in the server's browser
/// build, where the browser offers to open it in the app instead.
pub(crate) fn browser_link(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "collab.browserLink";
    let link = crate::params::req_string(CMD, p, "link")?.trim().to_string();
    if !link.to_ascii_lowercase().starts_with("figcraft://join?") {
        return Err(crate::bad(CMD, "`link` must be an invite link, figcraft://join?…"));
    }
    // A session an app hosts on the local network has no server, and so no browser build.
    let Some(server) = crate::org_design::link_query(&link, "server").map(plain_server).filter(|s| !s.is_empty()) else {
        return Ok(json!({"link": link, "url": null, "why": "the link is for the local network: it has no browser address"}));
    };
    let req = NetRequest::Hosting { server, file: String::new(), owner: String::new(), req: Some(Admin::Web) };
    let web = match s.net(req)?.0 {
        NetReply::Hosting(Ok((_, Some(AdminReply::Web { web })))) => web.trim().to_string(),
        // A server older than browser addresses can't read the question.
        NetReply::Hosting(Err(why)) if !why.contains("couldn't be read") => return Ok(json!({"link": link, "url": null, "why": why})),
        _ => String::new(),
    };
    if web.is_empty() || !valid_web(&web) || web.contains('?') {
        return Ok(json!({"link": link, "url": null, "why": "the server doesn't say where its browser build is: its operator sets `web_url`"}));
    }
    Ok(json!({"link": link, "url": format!("{web}#join={}", escaped(&link)), "why": null}))
}

/// `s` with every byte but the unreserved ones percent-escaped (a link put in an address).
pub(crate) fn escaped(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `s` with its percent escapes undone; `None` when one is broken or the result isn't text.
fn unescaped(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A file id as servers make them (and nothing a link could be bent with).
fn valid_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A browser build's address as the server gave it, when it is one.
pub(crate) fn valid_web(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://"))
        && s.len() <= 500
        && !s.contains(|c: char| c.is_whitespace() || c.is_control() || c == '#')
}

/// The team list in a server's answer, made safe to show (anything may arrive).
fn listed(web: String, files: Vec<figcraft_collab::message::TeamFile>) -> TeamList {
    let files = files
        .into_iter()
        .filter(|f| valid_id(&f.file.id))
        .take(MAX_TEAM)
        .map(|f| TeamFile {
            name: f.file.name.trim().chars().filter(|c| !c.is_control()).take(256).collect(),
            file: f.file.id,
            updated: f.file.updated,
            people: f.file.people,
            access: f.access,
        })
        .collect();
    TeamList::Files { web: if valid_web(&web) { web } else { String::new() }, files }
}

impl Session {
    /// Ask the server in Preferences for its team list (none asked when online sharing is off,
    /// without the network, or of FigCraft's public server: it keeps none).
    pub(crate) fn team_refresh(&mut self) -> Result<()> {
        let server = plain_server(&self.prefs.publish_server);
        let public = same_server(&server, crate::live::UPSTREAM_SERVER);
        if server.is_empty() || public || self.live.link().is_none() || crate::file_access::network_refused().is_some() {
            self.live.team = None;
            return Ok(());
        }
        let req = NetRequest::Hosting { server: server.clone(), file: String::new(), owner: String::new(), req: Some(Admin::Team) };
        let list = match self.net(req)?.0 {
            NetReply::Hosting(Ok((_, Some(AdminReply::Team { web, files })))) => listed(web, files),
            // No team list there; a server older than team lists can't read the question.
            NetReply::Hosting(Ok((_, Some(AdminReply::Failed { .. })))) => TeamList::None,
            NetReply::Hosting(Err(why)) if why.contains("couldn't be read") => TeamList::None,
            NetReply::Hosting(Err(why)) => TeamList::Offline(why),
            _ => TeamList::None,
        };
        self.live.team = Some(Team { server, list });
        Ok(())
    }

    /// The team list of the server in Preferences, as asked last: `None` when it wasn't asked (or
    /// Preferences name another server now).
    pub fn team(&self) -> Option<&Team> {
        self.live.team.as_ref().filter(|t| same_server(&t.server, &self.prefs.publish_server))
    }

    /// The team list as `collab.files` gives it.
    pub(crate) fn team_json(&self) -> Value {
        let Some(t) = self.team() else { return Value::Null };
        let (state, reason, web, files) = match &t.list {
            TeamList::Files { web, files } => ("listed", None, Some(web.as_str()).filter(|w| !w.is_empty()), files.as_slice()),
            TeamList::None => ("none", None, None, &[][..]),
            TeamList::Offline(why) => ("offline", Some(why.as_str()), None, &[][..]),
        };
        let files: Vec<Value> = files
            .iter()
            .map(|f| {
                json!({
                    "file": f.file,
                    "name": f.name,
                    "updated": f.updated,
                    "people": f.people,
                    "access": f.access.id(),
                    "link": team_link(&t.server, &f.file),
                    "webLink": web.map(|w| web_link(w, &t.server, &f.file)),
                })
            })
            .collect();
        json!({"server": t.server, "host": server_host(&t.server), "state": state, "reason": reason, "web": web, "files": files})
    }
}
