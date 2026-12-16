//! `migrate`: bring design files from other apps into an organization's project on the server.
//! Each file is opened (imported) here, kept on the server as your account's, put in the project,
//! and listed with what its import left out or changed. Signing in uses its own session, so the
//! desktop app's sign-in is never renewed (and so never replaced) from here.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use figcraft_engine::Session;
use serde_json::{Value, json};

use crate::{CliError, CliResult, Io};

/// What `migrate` was asked.
pub struct Plan {
    pub paths: Vec<String>,
    pub org: String,
    pub project: String,
    pub create_project: bool,
    pub email: Option<String>,
    pub server: Option<String>,
    pub dry_run: bool,
}

/// The variable that may carry the password (never a flag: it would show in the shell history).
pub const PASSWORD_VAR: &str = "KLIGMA_PASSWORD";

/// Extensions `migrate` brings in (a `.json` is a REST API file JSON; `*.variables.json` beside it
/// is read with it, not on its own).
const KINDS: &[&str] = &["fig", "json", "sketch", "xd", "penpot", "figcraft"];

/// Most files one run brings in.
const MAX_FILES: usize = 2_000;

/// The files `paths` name: files as given, folders searched (not following links) for the kinds
/// `migrate` reads, in name order.
pub fn files(paths: &[String]) -> CliResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    for p in paths {
        let path = PathBuf::from(p);
        let meta = std::fs::metadata(&path).map_err(|e| CliError::Usage(format!("{p}: {e}")))?;
        if meta.is_dir() {
            walk(&path, &mut out, 0)?;
        } else {
            out.push(path);
        }
    }
    out.dedup();
    if out.len() > MAX_FILES {
        return Err(CliError::Usage(format!("{} files: at most {MAX_FILES} in one run", out.len())));
    }
    Ok(out)
}

fn wanted(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    !name.starts_with('.') && !name.ends_with(".variables.json") && KINDS.contains(&ext.as_str())
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) -> CliResult<()> {
    if depth > 16 {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> =
        std::fs::read_dir(dir).map_err(|e| CliError::Failed(format!("{}: {e}", dir.display())))?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        // A REST export's images sit in `images/` beside its JSON: not files to bring in.
        if meta.is_dir() && path.file_name().is_some_and(|n| n != "images") {
            walk(&path, out, depth + 1)?;
        } else if meta.is_file() && wanted(&path) {
            out.push(path);
        }
    }
    Ok(())
}

/// The app's sign-in record for `server`, read from its settings (never written back): the user
/// name to sign in with and the one whose password the system's store may keep.
fn app_logins(server: &str) -> (Option<String>, Vec<figcraft_engine::account::RememberedLogin>) {
    let Some(dir) = crate::live::settings_dir() else { return (None, Vec::new()) };
    let Some(prefs) = std::fs::read_to_string(dir.join("state.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|mut v| v.get_mut("prefs").map(Value::take))
        .and_then(|p| serde_json::from_value::<figcraft_engine::Prefs>(p).ok())
    else {
        return (None, Vec::new());
    };
    let email = prefs.accounts.iter().find(|a| a.server == server).map(|a| a.email.clone());
    (email, prefs.remembered_logins)
}

fn ex(s: &mut Session, cmd: &str, p: Value) -> Result<Value, String> {
    s.execute(cmd, &p).map_err(|e| e.to_string())
}

/// Sign in to `server` in this run's own session: the password from [`PASSWORD_VAR`], else the
/// one the app keeps in the system's password store for that user name.
fn sign_in(s: &mut Session, server: &str, email: Option<String>) -> CliResult<String> {
    let (app_email, remembered) = app_logins(server);
    let remembered_login = remembered.iter().find(|r| r.server == server).map(|r| r.login.clone());
    let login = email
        .or(remembered_login)
        .or(app_email)
        .ok_or_else(|| CliError::Usage(format!("no user name for {server}: pass --email (sign in to Kligma once, or set {PASSWORD_VAR} too)")))?;
    s.prefs.remembered_logins = remembered;
    let password = std::env::var(PASSWORD_VAR).unwrap_or_default();
    let r = ex(s, "account.signInPassword", json!({"server": server, "email": login, "password": password})).map_err(|e| {
        if password.is_empty() && e.contains("give `login`") {
            CliError::Usage(format!(
                "no password for {login}: set {PASSWORD_VAR}, or sign in to Kligma with \"Remember\" on so it is kept in this computer's password store"
            ))
        } else {
            CliError::Failed(format!("couldn't sign in to {server} as {login}: {e}"))
        }
    })?;
    Ok(r["account"]["email"].as_str().unwrap_or(&login).to_string())
}

/// The id of the item of `list` whose `key` id or name is `wanted` (names ignore case).
fn find(list: &Value, key: &str, wanted: &str) -> Option<String> {
    let items = list.as_array()?;
    let w = wanted.trim();
    let by = |f: &dyn Fn(&Value) -> bool| items.iter().find(|i| f(i)).and_then(|i| i[key].as_str()).map(str::to_string);
    by(&|i| i[key].as_str() == Some(w)).or_else(|| by(&|i| i["name"].as_str().is_some_and(|n| n.trim().eq_ignore_ascii_case(w))))
}

/// The organization and project files go into, by id or name; the project is made when asked.
fn target(s: &mut Session, server: &str, plan: &Plan) -> CliResult<(String, String, String)> {
    let orgs = ex(s, "org.list", json!({"server": server})).map_err(CliError::Failed)?;
    let org = find(&orgs["orgs"], "org", &plan.org).ok_or_else(|| {
        let names: Vec<&str> = orgs["orgs"].as_array().into_iter().flatten().filter_map(|o| o["name"].as_str()).collect();
        CliError::Usage(format!("you aren't in an organization named {:?} on {server} (yours: {})", plan.org, names.join(", ")))
    })?;
    let projects = ex(s, "project.list", json!({"server": server, "org": org})).map_err(CliError::Failed)?;
    if let Some(id) = find(&projects["projects"], "project", &plan.project) {
        let name = projects["projects"].as_array().into_iter().flatten().find(|p| p["project"] == id.as_str()).and_then(|p| p["name"].as_str());
        return Ok((org, id.clone(), name.unwrap_or(&id).to_string()));
    }
    if !plan.create_project {
        let names: Vec<&str> = projects["projects"].as_array().into_iter().flatten().filter_map(|p| p["name"].as_str()).collect();
        return Err(CliError::Usage(format!(
            "the organization has no project named {:?} (its projects: {}); pass --create-project to make it",
            plan.project,
            names.join(", ")
        )));
    }
    let made = ex(s, "project.create", json!({"server": server, "org": org, "name": plan.project.trim()})).map_err(CliError::Failed)?;
    let id = find(&made["projects"], "project", &plan.project).ok_or_else(|| CliError::Failed("the server didn't list the new project".into()))?;
    Ok((org, id, plan.project.trim().to_string()))
}

/// What became of one file.
struct Outcome {
    path: PathBuf,
    result: Result<Value, String>,
    warnings: Vec<String>,
}

/// Open `path` in a tab of its own: the import's warnings.
fn open(s: &mut Session, path: &Path) -> Result<Vec<String>, String> {
    let r = ex(s, "file.open", json!({"path": path.to_string_lossy()}))?;
    Ok(r["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(str::to_string)).collect())
}

/// Close every tab (the uploaded file's live session ends with its tab; nothing is saved here).
fn close_all(s: &mut Session) {
    while !s.docs.is_empty() {
        if s.execute("file.close", &json!({"index": 0, "force": true})).is_err() {
            break;
        }
    }
}

pub fn run(plan: &Plan, io: &mut Io) -> CliResult<i32> {
    let files = files(&plan.paths)?;
    if files.is_empty() {
        return Err(CliError::Usage(format!("no files to bring in ({})", KINDS.iter().map(|k| format!(".{k}")).collect::<Vec<_>>().join(", "))));
    }
    let mut s = Session::new();
    s.live.install(Box::new(figcraft_collab_net::NetLink::new(Arc::new(|| {}))));
    let server = plan.server.clone().unwrap_or_else(|| figcraft_engine::live::DEFAULT_SERVER.to_string());
    let target = if plan.dry_run {
        None
    } else {
        let who = sign_in(&mut s, &server, plan.email.clone())?;
        let (org, project, name) = target(&mut s, &server, plan)?;
        outln!(io, "Signed in to {server} as {who}; bringing {} file(s) into {name}", files.len());
        Some((org, project, name))
    };
    let mut done = Vec::with_capacity(files.len());
    for path in files {
        close_all(&mut s);
        let warnings = match open(&mut s, &path) {
            Ok(w) => w,
            Err(e) => {
                done.push(Outcome { path, result: Err(e), warnings: Vec::new() });
                continue;
            }
        };
        let result = match &target {
            None => Ok(json!({"name": s.ds().map(|d| d.doc.name.clone()).unwrap_or_default()})),
            Some((org, project, _)) => {
                let name = s.ds().map(|d| d.doc.name.clone()).unwrap_or_default();
                ex(&mut s, "project.moveOpenFile", json!({"server": server, "org": org, "project": project})).map(|mut r| {
                    r["name"] = json!(name);
                    r
                })
            }
        };
        report(io, &path, &result, &warnings);
        done.push(Outcome { path, result, warnings });
    }
    close_all(&mut s);
    let failed: Vec<&Outcome> = done.iter().filter(|o| o.result.is_err()).collect();
    let warned = done.iter().filter(|o| o.result.is_ok() && !o.warnings.is_empty()).count();
    let verb = if plan.dry_run { "would come in" } else { "brought in" };
    outln!(io, "\n{} of {} {verb}; {warned} with notes; {} failed", done.len() - failed.len(), done.len(), failed.len());
    for o in &failed {
        errln!(io, "error: {}: {}", o.path.display(), o.result.as_ref().err().map(String::as_str).unwrap_or_default());
    }
    let _ = io.out.flush();
    Ok(i32::from(!failed.is_empty()))
}

fn report(io: &mut Io, path: &Path, result: &Result<Value, String>, warnings: &[String]) {
    match result {
        Ok(r) => {
            let name = r["name"].as_str().unwrap_or_default();
            let file = r["file"].as_str().map(|f| format!(" (file {f})")).unwrap_or_default();
            outln!(io, "ok   {} → {name}{file}", path.display());
        }
        Err(e) => outln!(io, "FAIL {}: {e}", path.display()),
    }
    for w in warnings.iter().take(20) {
        outln!(io, "       note: {w}");
    }
    if warnings.len() > 20 {
        outln!(io, "       … and {} more notes", warnings.len() - 20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_give_the_files_to_bring_in_and_leave_the_rest() {
        let dir = std::env::temp_dir().join(format!("kligma-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/images")).unwrap();
        for f in ["a/Home.json", "a/Home.variables.json", "a/images/x.json", "b.fig", "notes.txt", ".hidden.fig"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let found = files(&[dir.to_string_lossy().into_owned()]).unwrap();
        let names: Vec<String> = found.iter().map(|p| p.strip_prefix(&dir).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["a/Home.json", "b.fig"], "variables and images go with their file, other files stay");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
