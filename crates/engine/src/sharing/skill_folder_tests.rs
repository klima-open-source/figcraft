//! Skill folders as Claude Code keeps them: what is packed, what is left out, what is refused.

use std::path::{Path, PathBuf};

use super::skill_folder::{pack, scan};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let d = std::env::temp_dir().join(format!("figcraft-skill-folder-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Scratch(d)
}

fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

const SKILL: &str = "---\nname: Web Nuxt\ndescription: Implement designs in the Nuxt app.\n---\nRead references/style.md first.\n";

/// A skill's folder packs with its nested references; hidden files, node_modules and binaries
/// stay out, the binaries named; the package reads back as the skill its SKILL.md describes.
#[test]
fn a_folder_packs_its_text_files_and_names_what_it_leaves_out() {
    let s = scratch("pack");
    let dir = s.0.join("web-nuxt");
    put(&dir, "SKILL.md", SKILL.as_bytes());
    put(&dir, "references/style.md", b"# Style");
    put(&dir, "references/deep/tokens.json", b"{}");
    put(&dir, ".git/config", b"[core]");
    put(&dir, ".DS_Store", b"junk");
    put(&dir, "node_modules/x/index.js", b"module.exports = 1");
    put(&dir, "assets/logo.png", b"\x89PNG\r\n\x1a\n");
    let (bytes, found) = pack(&dir).unwrap();
    assert_eq!((found.name.as_str(), found.files), ("Web Nuxt", 3), "{found:?}");
    assert_eq!(found.left_out, ["assets/logo.png"]);
    let skill = figcraft_format::skill::read(&bytes).unwrap();
    let paths: Vec<&str> = skill.files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, ["references/deep/tokens.json", "references/style.md"]);
}

/// A folder of skills lists each one by name; one that can't be imported says why.
#[test]
fn a_folder_of_skills_lists_each_and_says_why_one_cant_go() {
    let s = scratch("scan");
    put(&s.0, "web/SKILL.md", SKILL.as_bytes());
    put(&s.0, "broken/SKILL.md", b"no header here");
    put(&s.0, "notes/readme.md", b"not a skill");
    let found = scan(&s.0).unwrap();
    let names: Vec<(&str, bool)> = found.iter().map(|f| (f.name.as_str(), f.error.is_some())).collect();
    assert_eq!(names, [("broken", true), ("Web Nuxt", false)], "folders without a SKILL.md aren't skills");
    // The skill's own folder is the one skill.
    assert_eq!(scan(&s.0.join("web")).unwrap().len(), 1);
}

/// More than a skill may take is refused before anything travels.
#[test]
fn a_folder_bigger_than_a_skill_is_refused() {
    let s = scratch("big");
    put(&s.0, "SKILL.md", SKILL.as_bytes());
    put(&s.0, "references/huge.md", &vec![b'a'; (figcraft_format::skill::MAX_EXPANDED_BYTES + 1) as usize]);
    assert!(pack(&s.0).unwrap_err().contains("KiB"));
}

/// A link that leads outside the skill's folder refuses it; one to a file inside is followed.
#[cfg(unix)]
#[test]
fn a_link_outside_the_folder_refuses_it() {
    let s = scratch("links");
    let dir = s.0.join("skill");
    put(&dir, "SKILL.md", SKILL.as_bytes());
    put(&dir, "references/style.md", b"# Style");
    std::os::unix::fs::symlink(dir.join("references/style.md"), dir.join("style-link.md")).unwrap();
    assert_eq!(pack(&dir).unwrap().1.files, 3, "a link inside is a file of the skill");
    put(&s.0, "secret.md", b"outside");
    std::os::unix::fs::symlink(s.0.join("secret.md"), dir.join("leak.md")).unwrap();
    assert!(pack(&dir).unwrap_err().contains("outside"));
}
