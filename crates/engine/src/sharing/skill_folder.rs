//! Skills kept as folders on this computer, as Claude Code keeps them (`~/.claude/skills/<name>/`
//! with a `SKILL.md` and the files it refers to): found ([`scan`]) and packed as `.skill`
//! packages ([`pack`]) for an organization (`org.scanSkills`, `org.importSkills`).
//!
//! A folder is packed with every text file in it, its subfolders included. Hidden files and
//! folders (`.git`, `.DS_Store`…), `node_modules` and `__pycache__` are left out; so are files that
//! aren't text (an agent can't read them), which are named. A link to something inside the folder
//! is followed (a folder once: a link back to one already gone through is left out); a link that
//! leads outside it refuses the folder. The package keeps to the limits the server takes
//! ([`figcraft_format::skill::MAX_FILES`] and the sizes beside it), checked here so the person
//! learns why before anything travels.
//!
//! Every path is read through [`crate::file_access`], so an agent's command stays inside its
//! automation roots.

use std::path::{Path, PathBuf};

use figcraft_format::skill;

use crate::file_access;

/// Folders never packed: tools' own, not the skill's.
const LEFT_OUT_DIRS: &[&str] = &["node_modules", "__pycache__"];

/// A skill folder as found: what it is and what packing it takes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub dir: PathBuf,
    pub name: String,
    pub description: String,
    /// The text files packed (the `SKILL.md` among them), and their bytes.
    pub files: usize,
    pub bytes: u64,
    /// Files left out: not text, or a link to a folder.
    pub left_out: Vec<String>,
    /// Why it can't be packed, when it can't.
    pub error: Option<String>,
}

/// The folder Claude Code keeps a person's skills in: `~/.claude/skills`.
pub fn default_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let home = PathBuf::from(home);
    home.is_absolute().then(|| home.join(".claude").join("skills"))
}

/// Whether `dir` is a skill's folder (it holds a `SKILL.md`).
fn is_skill(dir: &Path) -> bool {
    file_access::metadata(dir.join("SKILL.md")).is_ok_and(|m| m.is_file())
}

/// The skills at `path`: the one it is, when it holds a `SKILL.md`, else each folder in it that
/// does, by name. A folder that can't be packed is listed with why.
pub fn scan(path: &Path) -> crate::Result<Vec<Found>> {
    if is_skill(path) {
        return Ok(vec![found(path)]);
    }
    let mut dirs: Vec<PathBuf> = file_access::read_dir(path)?
        .into_iter()
        .filter(|d| d.file_name().is_some_and(|n| !n.to_string_lossy().starts_with('.')) && file_access::is_dir(d) && is_skill(d))
        .collect();
    dirs.sort();
    Ok(dirs.iter().map(|d| found(d)).collect())
}

/// What packing `dir` takes, or why it can't be packed.
fn found(dir: &Path) -> Found {
    match collect(dir).and_then(|c| describe(dir, c)) {
        Ok((f, _)) => f,
        Err(e) => Found { dir: dir.to_path_buf(), name: folder_name(dir), error: Some(e), ..Found::default() },
    }
}

/// The package of the skill in `dir` (a `.skill` zip), with what it holds.
pub fn pack(dir: &Path) -> Result<(Vec<u8>, Found), String> {
    let (found, files) = describe(dir, collect(dir)?)?;
    let bytes = skill::pack(&folder_name(dir), &files)?;
    Ok((bytes, found))
}

fn folder_name(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "skill".into())
}

/// Files by path inside the skill's folder, with their bytes.
type Files = Vec<(String, Vec<u8>)>;

/// The text files of a folder, by path inside it, and those left out.
struct Collected {
    files: Files,
    left_out: Vec<String>,
}

/// `dir`'s name and description from its `SKILL.md`, and the limits checked.
fn describe(dir: &Path, c: Collected) -> Result<(Found, Files), String> {
    let md = c.files.iter().find(|(p, _)| p == "SKILL.md").ok_or("the folder holds no SKILL.md")?;
    let text = std::str::from_utf8(&md.1).map_err(|_| "its SKILL.md isn't UTF-8 text".to_string())?;
    let (name, description, _) = skill::header(text)?;
    let bytes: u64 = c.files.iter().map(|(_, b)| b.len() as u64).sum();
    if c.files.len() > skill::MAX_FILES {
        return Err(format!("it holds {} text files; a skill holds at most {}", c.files.len(), skill::MAX_FILES));
    }
    if bytes > skill::MAX_EXPANDED_BYTES {
        return Err(format!("its files take {} KiB; a skill takes at most {} KiB", bytes >> 10, skill::MAX_EXPANDED_BYTES >> 10));
    }
    let found = Found { dir: dir.to_path_buf(), name, description, files: c.files.len(), bytes, left_out: c.left_out, error: None };
    Ok((found, c.files))
}

/// Every text file under `dir`, read, by path inside it; files that aren't text are named.
fn collect(dir: &Path) -> Result<Collected, String> {
    let root = file_access::real_path(dir).map_err(|e| e.to_string())?;
    let mut out = Collected { files: Vec::new(), left_out: Vec::new() };
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    // The folders gone through, where they really are: a link back to one isn't gone through again.
    let mut visited = std::collections::BTreeSet::from([root.clone()]);
    // Read at most a little past what a package may hold: a bigger folder is refused anyway.
    let (mut seen, mut read) = (0usize, 0u64);
    while let Some((at, prefix)) = stack.pop() {
        let mut entries = file_access::read_dir(&at).map_err(|e| e.to_string())?;
        entries.sort();
        for entry in entries {
            let name = entry.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.starts_with('.') || name.is_empty() {
                continue;
            }
            let rel = format!("{prefix}{name}");
            // Where it really is: a link that leads out of the folder refuses it.
            let real = file_access::real_path(&entry).map_err(|_| format!("{rel} is a link that leads nowhere"))?;
            if !real.starts_with(&root) {
                return Err(format!("{rel} is a link to outside the skill's folder"));
            }
            let meta = file_access::metadata(&entry).map_err(|e| e.to_string())?;
            if meta.is_dir() {
                if LEFT_OUT_DIRS.contains(&name.as_str()) {
                    continue;
                }
                if !visited.insert(real) {
                    out.left_out.push(format!("{rel}/"));
                    continue;
                }
                stack.push((entry, format!("{rel}/")));
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            seen += 1;
            if seen > skill::MAX_FILES * 4 {
                return Err(format!("it holds more than {} files; a skill holds at most {}", skill::MAX_FILES * 4, skill::MAX_FILES));
            }
            if !skill::text_by_name(&rel) {
                out.left_out.push(rel);
                continue;
            }
            if meta.len() > skill::MAX_EXPANDED_BYTES || read + meta.len() > skill::MAX_EXPANDED_BYTES {
                return Err(format!("its files take more than {} KiB; a skill takes at most that", skill::MAX_EXPANDED_BYTES >> 10));
            }
            let bytes = file_access::read_capped(&entry, skill::MAX_EXPANDED_BYTES).map_err(|e| e.to_string())?;
            read += bytes.len() as u64;
            if skill::kept_as_text(&rel, &bytes) {
                out.files.push((rel, bytes));
            } else {
                out.left_out.push(rel);
            }
        }
    }
    out.files.sort();
    out.left_out.sort();
    Ok(out)
}
