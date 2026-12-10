//! Skill packages: the instructions an agent follows for a kind of work, as a `.skill` file (a zip
//! holding a `SKILL.md`, at its root or in its one folder, beside other files the instructions
//! refer to) or a lone `SKILL.md`. The `SKILL.md` opens with a header naming the skill:
//!
//! ```text
//! ---
//! name: Nuxt frontend
//! description: Implement a design in the Nuxt app (when to use it, in a line).
//! ---
//! The instructions.
//! ```
//!
//! Only text files are kept (an agent reads them); others are listed as skipped. A
//! `figcraft.connect.json` beside the `SKILL.md` is the skill's component mappings. Everything is
//! read within the limits below: a package that asks for more, or names a path outside itself,
//! is refused.

/// The largest package taken (2 MiB), what it may expand to (8 MiB), and the most files it holds.
pub const MAX_PACKAGE_BYTES: usize = 2 << 20;
pub const MAX_EXPANDED_BYTES: u64 = 8 << 20;
pub const MAX_FILES: usize = 200;
/// The longest name and description a skill has, and the most characters its instructions hold.
pub const MAX_NAME: usize = 100;
pub const MAX_DESCRIPTION: usize = 1024;
pub const MAX_INSTRUCTIONS: usize = 100_000;

/// The file the instructions are in, and the one with the component mappings.
const SKILL_MD: &str = "SKILL.md";
const MAPPINGS: &str = "figcraft.connect.json";

/// Files kept, by extension: what an agent reads as text.
const TEXT: &[&str] = &[
    "md", "markdown", "txt", "text", "rst", "json", "jsonc", "yaml", "yml", "toml", "ini", "cfg", "conf", "env", "csv", "tsv", "xml", "html", "htm",
    "css", "scss", "sass", "less", "js", "mjs", "cjs", "jsx", "ts", "tsx", "vue", "svelte", "astro", "py", "rb", "php", "go", "rs", "java", "kt",
    "kts", "swift", "dart", "c", "h", "cc", "cpp", "hpp", "cs", "sh", "bash", "zsh", "ps1", "sql", "graphql", "gql", "svg", "liquid", "hbs",
    "mustache", "twig", "erb", "j2", "jinja",
];

/// A skill read from its package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The `SKILL.md` after its header.
    pub instructions: String,
    /// The other text files, by path inside the package (the `SKILL.md`'s folder is the root).
    pub files: Vec<(String, String)>,
    /// The component mappings (a `figcraft.connect.json`), when it has them.
    pub mappings: Option<String>,
    /// Files left out because they aren't text, by path.
    pub skipped: Vec<String>,
}

/// Whether a file at `rel` (a path inside the skill's folder) is kept as text by its name: the
/// `SKILL.md`, or an extension an agent reads. Its bytes must also be UTF-8 without NUL
/// ([`kept_as_text`]).
pub fn text_by_name(rel: &str) -> bool {
    let ext = rel.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    rel == SKILL_MD || TEXT.contains(&ext.as_str())
}

/// Whether the file at `rel` with `bytes` is kept in a package: text by name, UTF-8, no NUL.
pub fn kept_as_text(rel: &str, bytes: &[u8]) -> bool {
    text_by_name(rel) && std::str::from_utf8(bytes).is_ok_and(|t| rel == SKILL_MD || !t.contains('\0'))
}

/// A `.skill` package of `files` (paths inside the skill's folder, `/`-separated, the `SKILL.md`
/// among them), in one top folder named `top`: what [`read`] takes. Refused when it holds more
/// than a package may ([`MAX_FILES`], [`MAX_EXPANDED_BYTES`], [`MAX_PACKAGE_BYTES`]) or isn't a
/// skill (no `SKILL.md`, no name or description).
pub fn pack(top: &str, files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    use std::io::Write as _;
    let top: String = top.chars().filter(|c| !matches!(c, '/' | '\\') && !c.is_control()).collect();
    let top = if top.trim().is_empty() || top == "." || top == ".." { "skill".to_string() } else { top };
    if files.len() > MAX_FILES {
        return Err(format!("the skill's folder holds {} files; a skill holds at most {MAX_FILES}", files.len()));
    }
    let expanded: u64 = files.iter().map(|(_, b)| b.len() as u64).sum();
    if expanded > MAX_EXPANDED_BYTES {
        return Err(format!("the skill's files take {} KiB; a skill takes at most {} KiB", expanded >> 10, MAX_EXPANDED_BYTES >> 10));
    }
    if files.iter().any(|(p, _)| p.split('/').any(|c| c.is_empty() || c == "." || c == "..")) {
        return Err("a file of the skill names a path outside its folder".into());
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (path, bytes) in files {
            z.start_file(format!("{top}/{path}"), opts).map_err(|e| e.to_string())?;
            z.write_all(bytes).map_err(|e| e.to_string())?;
        }
        z.finish().map_err(|e| e.to_string())?;
    }
    let bytes = buf.into_inner();
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(format!("the skill packs to {} KiB; a skill takes at most {} KiB", bytes.len() >> 10, MAX_PACKAGE_BYTES >> 10));
    }
    read(&bytes)?;
    Ok(bytes)
}

/// The skill in `bytes`: a `.skill` package (zip) or a lone `SKILL.md`.
pub fn read(bytes: &[u8]) -> Result<Skill, String> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(format!("the skill is {} KiB; a skill takes at most {} KiB", bytes.len() >> 10, MAX_PACKAGE_BYTES >> 10));
    }
    if bytes.starts_with(b"PK") {
        return read_zip(bytes);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "a SKILL.md is UTF-8 text; a .skill file is a zip archive".to_string())?;
    let (name, description, instructions) = header(text)?;
    Ok(Skill { name, description, instructions, ..Skill::default() })
}

fn read_zip(bytes: &[u8]) -> Result<Skill, String> {
    let limits = craft_zip::Limits { max_entries: (MAX_FILES * 2) as u64, max_total_bytes: MAX_EXPANDED_BYTES };
    let mut zip = craft_zip::Archive::open(bytes, limits).map_err(|e| format!("the .skill file isn't a package that can be read: {e}"))?;
    if zip.has_traversal_component() {
        return Err("the .skill file names a path outside itself".into());
    }
    if zip.has_duplicate_names() {
        return Err("the .skill file holds two files of the same name".into());
    }
    // Every file, by index: folders and the files macOS adds are left out.
    let mut entries = Vec::new();
    for i in 0..zip.len() {
        let name = zip.entry_name(i).map_err(|e| e.to_string())?.ok_or("the .skill file names a path outside itself")?;
        if zip.entry_is_symlink(i).map_err(|e| e.to_string())? == Some(true) {
            return Err(format!("the .skill file holds a link ({name}); a skill holds files only"));
        }
        if zip.entry_is_dir(i).map_err(|e| e.to_string())? == Some(true) || name.ends_with('/') {
            continue;
        }
        let base = name.rsplit('/').next().unwrap_or_default();
        if name.starts_with("__MACOSX/") || base == ".DS_Store" || base.is_empty() {
            continue;
        }
        entries.push((i, name.replace('\\', "/")));
    }
    if entries.len() > MAX_FILES {
        return Err(format!("the .skill file holds {} files; a skill holds at most {MAX_FILES}", entries.len()));
    }
    let root = skill_folder(&entries)?;
    let mut skill = Skill::default();
    let mut found = false;
    for (i, path) in entries {
        let rel = &path[root.len()..];
        if !text_by_name(rel) {
            skill.skipped.push(rel.to_string());
            continue;
        }
        let data = zip.read_index(i, MAX_EXPANDED_BYTES).map_err(|e| format!("the .skill file: {e}"))?.unwrap_or_default();
        let Ok(text) = String::from_utf8(data) else {
            if rel == SKILL_MD {
                return Err("the SKILL.md isn't UTF-8 text".into());
            }
            skill.skipped.push(rel.to_string());
            continue;
        };
        if text.contains('\0') && rel != SKILL_MD {
            skill.skipped.push(rel.to_string());
            continue;
        }
        if rel == SKILL_MD {
            let (name, description, instructions) = header(&text)?;
            (skill.name, skill.description, skill.instructions) = (name, description, instructions);
            found = true;
        } else if rel == MAPPINGS {
            check_mappings(&text)?;
            skill.mappings = Some(text);
        } else {
            skill.files.push((rel.to_string(), text));
        }
    }
    if !found {
        return Err("the .skill file holds no SKILL.md".into());
    }
    skill.files.sort();
    skill.skipped.sort();
    Ok(skill)
}

/// The folder the `SKILL.md` is in: the package's root, or its one top folder.
fn skill_folder(entries: &[(usize, String)]) -> Result<String, String> {
    if entries.iter().any(|(_, p)| p == SKILL_MD) {
        return Ok(String::new());
    }
    let top = entries.first().and_then(|(_, p)| p.split_once('/')).map(|(t, _)| format!("{t}/"));
    match top {
        Some(top) if entries.iter().all(|(_, p)| p.starts_with(&top)) && entries.iter().any(|(_, p)| *p == format!("{top}{SKILL_MD}")) => Ok(top),
        _ => Err("a .skill file holds its SKILL.md at its root or in its one folder".into()),
    }
}

/// The name, description and instructions of a `SKILL.md`.
pub fn header(text: &str) -> Result<(String, String, String), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let rest = text.strip_prefix("---\n").ok_or("a SKILL.md opens with a header between --- lines that gives its name and description")?;
    let (head, body) = match rest.split_once("\n---\n") {
        Some(parts) => parts,
        None => (rest.strip_suffix("\n---").ok_or("the SKILL.md's header has no closing --- line")?, ""),
    };
    let field = |key: &str| -> String {
        let mut lines = head.lines();
        while let Some(line) = lines.next() {
            let Some(value) = line.strip_prefix(key).and_then(|r| r.strip_prefix(':')) else { continue };
            let value = value.trim();
            // A folded (`>`) or literal (`|`) block: the indented lines that follow.
            if value.starts_with('>') || value.starts_with('|') {
                let block: Vec<&str> =
                    lines.by_ref().take_while(|l| l.starts_with(' ') || l.starts_with('\t') || l.is_empty()).map(str::trim).collect();
                return block.join(" ").trim().to_string();
            }
            return value.trim_matches(|c| c == '"' || c == '\'').to_string();
        }
        String::new()
    };
    let one_line = |s: String, max: usize| {
        s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().chars().take(max).collect::<String>()
    };
    let name = one_line(field("name"), MAX_NAME);
    let description = one_line(field("description"), MAX_DESCRIPTION);
    if name.is_empty() || description.is_empty() {
        return Err("the SKILL.md's header gives no name or no description".into());
    }
    let instructions = body.trim().to_string();
    if instructions.chars().count() > MAX_INSTRUCTIONS {
        return Err(format!("the SKILL.md's instructions hold more than {MAX_INSTRUCTIONS} characters"));
    }
    Ok((name, description, instructions))
}

/// Whether `text` is a connect file: `{"version": 1, "links": [...]}`, each link naming a
/// component, a language, a code name and a template. The templates are checked against the
/// design's components when the app brings them into a file.
pub fn check_mappings(text: &str) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("the figcraft.connect.json isn't JSON: {e}"))?;
    if v.get("version").is_some_and(|x| x.as_u64() != Some(1)) {
        return Err("the figcraft.connect.json is a connect file of version 1".into());
    }
    let links = v
        .get("links")
        .and_then(serde_json::Value::as_array)
        .ok_or("the figcraft.connect.json is a connect file: {\"version\": 1, \"links\": [...]}")?;
    for (i, l) in links.iter().enumerate() {
        if !["component", "language", "name", "template"].iter().all(|k| l.get(*k).is_some_and(serde_json::Value::is_string)) {
            return Err(format!("component mapping {} of the figcraft.connect.json needs component, language, name and template", i + 1));
        }
    }
    Ok(())
}
