//! One remote MCP session: a design session without a window (`figcraft_mcp::Headless`) on a
//! thread of its own, for one person, answering their assistant's messages one at a time.
//!
//! It reaches nothing on this machine: its automation roots let it read and write no file, and
//! reach no server but this one's own hub. It opens files as the person: the hub gives their
//! personal link to a file for what they may do with it (`Admin::OpenFile`), and the session joins
//! it like any app, so every change syncs to whoever has the file open, and the hub refuses what
//! the person may not do. The tools that work with files on a computer (`open_file` with a path,
//! `save_file`, `export`, …) are left out; [`REMOTE_TOOLS`] take their place.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use figcraft_collab::message::{Access, Admin, AdminReply, FileInfo, ProjectInfo};
use figcraft_collab_net::{Endpoint, NetLimits, manage};
use figcraft_engine::file_access::{Roots, confined};
use figcraft_mcp::{Headless, Server, ToolResult};
use serde_json::{Value, json};

/// A session ends after this long without a message (its files are left).
pub const IDLE: Duration = Duration::from_secs(30 * 60);
/// How long a request to the hub may take.
const HUB_WAIT: Duration = Duration::from_secs(20);
/// How long opening a file may take before the tool gives up waiting (it may still arrive).
const OPEN_WAIT: Duration = Duration::from_secs(30);

/// How long the session may act as the person with the token their request came with (seconds):
/// each request hands it the token again.
const ACT_AS: u64 = 600;
/// Most organizations, projects and files `list_files` goes through.
const MAX_ORGS: usize = 20;
const MAX_PROJECTS: usize = 100;
const MAX_FILES: usize = 500;

/// The tools that work with files on a computer: not offered here.
pub const LOCAL_TOOLS: &[&str] =
    &["open_file", "save_file", "export", "export_assets", "compare_design", "sync_mappings", "agent_folders", "inspect_ui"];
/// The tools only the remote server has.
pub const REMOTE_TOOLS: &[&str] = &["list_files", "open_file", "new_file"];

/// What the session says about itself on `initialize`, after the usual instructions.
const NOTE: &str = " This is Kligma's remote server: you design in the files of the person who signed in, on the \
server, without a window. Start with list_files (their organizations, projects and files), then open_file {file} \
(or new_file {org, project, name}) before anything else: every other tool acts on the open file (or the one `document` \
names), and each change syncs live to everyone who has the file open, as a collaborator named after you. You can only \
do what the person may do with each file (a file they may only view refuses edits). Files on a computer can't be \
reached here: look at your work with screenshot, and read it with inspect_document, get_node and design_context.";

/// This server's own hub, as the sessions reach it.
#[derive(Clone, Debug)]
pub struct Hub {
    pub endpoint: Endpoint,
    pub limits: NetLimits,
}

impl Hub {
    /// Its address as a join link names it (`ws://127.0.0.1:47900/`).
    pub fn url(&self) -> String {
        format!("{}://{}{}", if self.endpoint.secure { "wss" } else { "ws" }, self.endpoint.host, self.endpoint.path)
    }

    /// Ask the hub as the person with access token `token`.
    pub fn ask(&self, token: &str, requests: Vec<Admin>) -> Result<Vec<AdminReply>, String> {
        manage::account(&self.endpoint, token, requests, &self.limits, HUB_WAIT).map(|(_, r)| r)
    }

    /// Who access token `token` is, as the hub sees it.
    pub fn who(&self, token: &str) -> Result<figcraft_collab::message::Account, String> {
        let (accounts, _) = manage::account(&self.endpoint, token, Vec::new(), &self.limits, HUB_WAIT)?;
        accounts.me.ok_or_else(|| "this server doesn't know the account (its sign-in wasn't accepted)".into())
    }
}

/// A message for the session, with the person's access token at the sign-in service now.
struct Job {
    msg: Value,
    token: String,
    reply: Sender<Option<Value>>,
}

/// A running session, as the server keeps it.
pub struct Handle {
    tx: Sender<Job>,
    /// Whose it is: the account's id.
    pub account: String,
    pub last: Instant,
}

impl Handle {
    /// Start a session for the account `account` named `name`.
    pub fn start(hub: Arc<Hub>, account: &str, name: &str) -> Result<Handle, String> {
        let (tx, rx) = channel::<Job>();
        let name = name.to_string();
        std::thread::Builder::new()
            .name("remote-mcp".into())
            .spawn(move || run(&hub, &name, &rx))
            .map_err(|e| format!("can't start a session: {e}"))?;
        Ok(Handle { tx, account: account.to_string(), last: Instant::now() })
    }

    /// Hand `msg` to the session and wait for its answer: `Some(None)` for a notification, `None`
    /// when the session has ended.
    pub fn send(&mut self, msg: Value, token: &str) -> Option<Option<Value>> {
        self.last = Instant::now();
        let (reply, answer) = channel();
        self.tx.send(Job { msg, token: token.to_string(), reply }).ok()?;
        answer.recv().ok()
    }
}

/// The roots a session runs under: no files, this hub only.
fn roots(hub: &Hub) -> Roots {
    Roots::none().with_allowed_servers(vec![hub.url()])
}

/// The session's thread: answers messages until none comes for [`IDLE`] or the server forgets it.
fn run(hub: &Hub, name: &str, rx: &Receiver<Job>) {
    let mut headless = Headless::new();
    headless.session.prefs.user_name = name.chars().take(64).collect();
    let mut s =
        Remote { server: Server::new(Box::new(headless)).with_roots(Some(roots(hub))), roots: Arc::new(roots(hub)), hub, opened: HashMap::new() };
    while let Ok(job) = rx.recv_timeout(IDLE) {
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.handle(job.msg, &job.token))).unwrap_or_else(|_| {
            log::warn!("remote mcp: a request failed inside the session");
            None
        });
        let _ = job.reply.send(out);
    }
}

struct Remote<'a> {
    server: Server,
    roots: Arc<Roots>,
    hub: &'a Hub,
    /// The files opened here: their document's id.
    opened: HashMap<String, u64>,
}

fn rpc(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

impl Remote<'_> {
    fn handle(&mut self, msg: Value, token: &str) -> Option<Value> {
        // The session's own organization and project commands go as the person (their token now),
        // as their app's would: a file opened from a project follows its organization's design system.
        let hub = self.hub.url();
        self.server.backend().act_as(&hub, token, ACT_AS);
        let method = msg.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
        let id = msg.get("id").cloned();
        match method.as_str() {
            "initialize" => {
                let mut r = self.server.handle(msg)?;
                if let Some(text) = r.pointer_mut("/result/instructions")
                    && let Some(t) = text.as_str()
                {
                    *text = json!(format!("{t}{NOTE}"));
                }
                Some(r)
            }
            "tools/list" => {
                let mut r = self.server.handle(msg)?;
                if let Some(tools) = r.pointer_mut("/result/tools").and_then(Value::as_array_mut) {
                    tools.retain(|t| !t["name"].as_str().is_some_and(|n| LOCAL_TOOLS.contains(&n)));
                    for (i, t) in definitions().into_iter().enumerate() {
                        tools.insert(i, t);
                    }
                }
                Some(r)
            }
            "tools/call" => {
                let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or_default().to_string();
                let args = msg.pointer("/params/arguments").cloned().unwrap_or(Value::Null);
                let result = match name.as_str() {
                    "list_files" => self.list_files(token),
                    "open_file" => self.open_file(token, &args),
                    "new_file" => self.new_file(token, &args),
                    n if LOCAL_TOOLS.contains(&n) => Err(format!(
                        "`{n}` works with files on a computer, which the remote server can't reach: use open_file {{file}} and screenshot"
                    )),
                    _ => return self.server.handle(msg),
                };
                let result = result.unwrap_or_else(ToolResult::error);
                Some(rpc(id?, result.to_value()))
            }
            _ => self.server.handle(msg),
        }
    }

    /// Run engine command `command` in the session, confined as the assistant's own calls are.
    fn exec(&mut self, command: &str, params: Value) -> Result<Value, String> {
        let roots = self.roots.clone();
        let backend = self.server.backend();
        confined(Some(&roots), || backend.call("engine.execute", json!({"command": command, "params": params})))
    }

    fn list_files(&mut self, token: &str) -> Result<ToolResult, String> {
        let replies = self.hub.ask(token, vec![Admin::Orgs, Admin::Mine, Admin::SharedWithMe])?;
        let mut it = replies.into_iter();
        let orgs = match it.next() {
            Some(AdminReply::Orgs(o)) => o,
            Some(AdminReply::Failed { reason }) => return Err(reason),
            _ => Vec::new(),
        };
        let files = |r: Option<AdminReply>| match r {
            Some(AdminReply::Mine(f) | AdminReply::Files(f)) => f.iter().take(MAX_FILES).map(file_json).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let (mine, shared) = (files(it.next()), files(it.next()));
        let orgs: Vec<_> = orgs.into_iter().take(MAX_ORGS).collect();
        let projects: Vec<Vec<ProjectInfo>> = if orgs.is_empty() {
            Vec::new()
        } else {
            self.hub
                .ask(token, orgs.iter().map(|o| Admin::Projects { org: o.id.clone() }).collect())?
                .into_iter()
                .map(|r| if let AdminReply::Projects(p) = r { p } else { Vec::new() })
                .collect()
        };
        let all: Vec<&ProjectInfo> = projects.iter().flatten().take(MAX_PROJECTS).collect();
        let project_files: Vec<Vec<FileInfo>> = if all.is_empty() {
            Vec::new()
        } else {
            self.hub
                .ask(token, all.iter().map(|p| Admin::ProjectFiles { org: p.org.clone(), project: p.id.clone() }).collect())?
                .into_iter()
                .map(|r| if let AdminReply::Files(f) = r { f } else { Vec::new() })
                .collect()
        };
        let files_of: HashMap<(&str, &str), &Vec<FileInfo>> = all.iter().map(|p| (p.org.as_str(), p.id.as_str())).zip(project_files.iter()).collect();
        let orgs: Vec<Value> = orgs
            .iter()
            .zip(projects.iter().chain(std::iter::repeat(&Vec::new())))
            .map(|(o, ps)| {
                json!({
                    "org": o.id, "name": o.name, "role": serde_json::to_value(o.role).unwrap_or(Value::Null),
                    "projects": ps.iter().map(|p| json!({
                        "project": p.id, "name": p.name, "yourAccess": access(p.yours),
                        "files": files_of.get(&(p.org.as_str(), p.id.as_str())).map_or_else(Vec::new, |f| f.iter().take(MAX_FILES).map(file_json).collect()),
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        Ok(ToolResult::json(&json!({"organizations": orgs, "yourFiles": mine, "sharedWithYou": shared})))
    }

    fn open_file(&mut self, token: &str, args: &Value) -> Result<ToolResult, String> {
        let file = args.get("file").and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
        if file.is_empty() || file.len() > 64 || !file.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err("give `file`: a file's id from list_files".into());
        }
        // Already open here: it comes to the front.
        if let Some(&doc) = self.opened.get(&file) {
            let docs = self.exec("doc.list", json!({}))?;
            if let Some(d) = docs.as_array().and_then(|a| a.iter().find(|d| d["id"].as_u64() == Some(doc))) {
                self.exec("doc.switch", json!({"index": d["index"]}))?;
                return Ok(ToolResult::json(&json!({"file": file, "document": doc, "name": d["name"], "alreadyOpen": true})));
            }
            self.opened.remove(&file);
        }
        // A file of an organization's project opens as the person's app opens it (`project.open`):
        // it follows the organization's design system, its official library on, and agents are
        // handed its standards. Run by the session itself (not an agent's command), so it may reach
        // this server as the person.
        let (session, access) = match self.place(token, &file)? {
            Some((org, project)) => {
                let backend = self.server.backend();
                let opened = backend.call(
                    "engine.execute",
                    json!({"command": "project.open", "params": {"server": self.hub.url(), "file": file, "org": org, "project": project}}),
                )?;
                let access = Access::parse(opened["access"].as_str().unwrap_or("view")).unwrap_or(Access::View);
                (opened["session"].clone(), access)
            }
            None => {
                let link = match self.hub.ask(token, vec![Admin::OpenFile { file: file.clone() }])?.pop() {
                    Some(AdminReply::Link(l)) => l,
                    Some(AdminReply::Failed { reason }) => return Err(reason),
                    _ => return Err("the server didn't give a way into that file".into()),
                };
                let invite = format!("figcraft://join?server={}&file={file}&token={}", self.hub.url(), link.token);
                let joined = self.exec("collab.join", json!({"link": invite}))?;
                (joined["session"].clone(), link.link.access)
            }
        };
        let until = Instant::now() + OPEN_WAIT;
        loop {
            // Waited for by the session itself: when the file arrives, it turns on the organization's
            // library and keeps its design system, which needs this server.
            let peers = self.server.backend().call("engine.execute", json!({"command": "collab.peers", "params": {}}))?;
            let me = peers["sessions"].as_array().and_then(|a| a.iter().find(|s| s["session"] == session)).cloned().unwrap_or(Value::Null);
            match me["status"].as_str() {
                Some("live") => {
                    let index = me["document"].as_u64();
                    let docs = self.exec("doc.list", json!({}))?;
                    let d = docs.as_array().and_then(|a| a.iter().find(|d| d["index"].as_u64() == index)).cloned().unwrap_or(Value::Null);
                    if let Some(i) = index {
                        self.exec("doc.switch", json!({"index": i}))?;
                    }
                    if let Some(doc) = d["id"].as_u64() {
                        self.opened.insert(file.clone(), doc);
                    }
                    let note = match access {
                        Access::Edit => "You may edit it.",
                        Access::Comment => "You may only look and comment: other edits are refused.",
                        Access::View => "You may only look at it: edits are refused.",
                    };
                    return Ok(ToolResult::json(
                        &json!({"file": file, "document": d["id"], "name": d["name"], "access": access.id(), "note": note, "people": me["peers"]}),
                    ));
                }
                Some("failed") => return Err(format!("couldn't open the file: {}", me["reason"].as_str().unwrap_or("the server refused it"))),
                None if me.is_null() && Instant::now() > until => return Err("the file didn't open".into()),
                _ if Instant::now() > until => {
                    return Err("the file is still on its way (a large file): call open_file again in a moment".into());
                }
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }

    /// The organization and project `file` is in, among the person's ([`MAX_ORGS`] organizations,
    /// [`MAX_PROJECTS`] projects); `None` for a file of no project of theirs.
    fn place(&self, token: &str, file: &str) -> Result<Option<(String, String)>, String> {
        let orgs = match self.hub.ask(token, vec![Admin::Orgs])?.pop() {
            Some(AdminReply::Orgs(o)) => o,
            _ => return Ok(None),
        };
        let orgs: Vec<_> = orgs.into_iter().take(MAX_ORGS).collect();
        if orgs.is_empty() {
            return Ok(None);
        }
        let projects: Vec<ProjectInfo> = self
            .hub
            .ask(token, orgs.iter().map(|o| Admin::Projects { org: o.id.clone() }).collect())?
            .into_iter()
            .flat_map(|r| if let AdminReply::Projects(p) = r { p } else { Vec::new() })
            .take(MAX_PROJECTS)
            .collect();
        if projects.is_empty() {
            return Ok(None);
        }
        let files = self.hub.ask(token, projects.iter().map(|p| Admin::ProjectFiles { org: p.org.clone(), project: p.id.clone() }).collect())?;
        Ok(projects
            .iter()
            .zip(files)
            .find(|(_, r)| matches!(r, AdminReply::Files(f) if f.iter().any(|f| f.id == file)))
            .map(|(p, _)| (p.org.clone(), p.id.clone())))
    }

    fn new_file(&mut self, token: &str, args: &Value) -> Result<ToolResult, String> {
        let get = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
        let (org, project) = (get("org"), get("project"));
        if org.is_empty() || project.is_empty() {
            return Err("give `org` and `project` (their ids, from list_files)".into());
        }
        let name = Some(get("name")).filter(|n| !n.is_empty()).unwrap_or_else(|| "Untitled".into());
        let name: String = name.chars().filter(|c| !c.is_control()).take(200).collect();
        let mut doc = figcraft_doc::Document::new(&name);
        doc.repair();
        let snapshot = figcraft_collab::Replica::new(doc).snapshot().map_err(|e| e.to_string())?;
        let file = match self.hub.ask(token, vec![Admin::Publish { name, snapshot }])?.pop() {
            Some(AdminReply::Published { file, .. } | AdminReply::Hosted { file, .. }) => file.id,
            Some(AdminReply::Failed { reason }) => return Err(reason),
            _ => return Err("the server didn't keep the new file".into()),
        };
        match self.hub.ask(token, vec![Admin::MoveFile { file: file.clone(), org, project: project.clone() }]).map(|mut r| r.pop()) {
            Ok(Some(AdminReply::Failed { reason })) | Err(reason) => {
                // Not left behind outside the project: it is empty.
                let _ = self.hub.ask(token, vec![Admin::Remove { file }]);
                return Err(format!("the new file couldn't go into the project: {reason}"));
            }
            _ => {}
        }
        self.open_file(token, &json!({"file": file}))
    }
}

fn access(a: Option<Access>) -> Value {
    a.map_or(json!("none"), |a| json!(a.id()))
}

fn file_json(f: &FileInfo) -> Value {
    json!({"file": f.id, "name": f.name, "updated": f.updated, "people": f.people})
}

/// The remote tools' definitions, as `tools/list` gives them.
fn definitions() -> Vec<Value> {
    let tool = |name: &str, title: &str, desc: &str, schema: Value, read_only: bool| {
        json!({"name": name, "title": title, "description": desc, "inputSchema": schema,
            "annotations": {"title": title, "readOnlyHint": read_only, "destructiveHint": false, "openWorldHint": false}})
    };
    vec![
        tool(
            "list_files",
            "List files",
            "The files you may open: your organizations with their projects and each project's files, the files that are yours, and the files shared with you. Each has its `file` id for open_file.",
            json!({"type": "object", "properties": {}}),
            true,
        ),
        tool(
            "open_file",
            "Open file",
            "Open a file from list_files by its `file` id, live: it comes to the front and every other tool acts on it; each change syncs to everyone in it. Returns its `document` id (for the `document` argument of the other tools when several are open) and what you may do with it (`access`: edit, comment or view).",
            json!({"type": "object", "properties": {"file": {"type": "string", "description": "The file's id, from list_files"}}, "required": ["file"]}),
            false,
        ),
        tool(
            "new_file",
            "New file",
            "Make an empty design file in a project (its `org` and `project` ids from list_files) and open it, as open_file does. You need to be allowed to add files to that project.",
            json!({"type": "object", "properties": {
                "org": {"type": "string", "description": "The organization's id"},
                "project": {"type": "string", "description": "The project's id"},
                "name": {"type": "string", "description": "The file's name (default Untitled)"}
            }, "required": ["org", "project"]}),
            false,
        ),
    ]
}
