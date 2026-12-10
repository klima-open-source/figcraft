//! Reading skill packages: where the SKILL.md may be, what is kept, and what is refused.

use std::io::Write;

use crate::skill::{MAX_FILES, read};

const SKILL: &str = "---\nname: Nuxt frontend\ndescription: Implement a design in the Nuxt app.\n---\nUse `components/ui`.\n";

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in files {
            z.start_file(*name, opts).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn a_package_in_one_folder_keeps_its_text_files_and_mappings() {
    let mappings = br#"{"version": 1, "links": [{"component": "Button", "language": "vue", "name": "UiButton", "template": "<UiButton />"}]}"#;
    let bytes = zip(&[
        ("nuxt/SKILL.md", SKILL.as_bytes()),
        ("nuxt/references/tokens.md", b"# Tokens"),
        ("nuxt/figcraft.connect.json", mappings),
        ("nuxt/assets/logo.png", b"\x89PNG\r\n"),
        ("__MACOSX/nuxt/._SKILL.md", b"junk"),
    ]);
    let s = read(&bytes).unwrap();
    assert_eq!((s.name.as_str(), s.instructions.as_str()), ("Nuxt frontend", "Use `components/ui`."));
    assert_eq!(s.files, [("references/tokens.md".to_string(), "# Tokens".to_string())], "paths are inside the skill's folder");
    assert!(s.mappings.is_some());
    assert_eq!(s.skipped, ["assets/logo.png"], "binaries are named, not kept");
}

#[test]
fn a_skill_md_at_the_root_or_alone_is_a_skill() {
    assert_eq!(read(&zip(&[("SKILL.md", SKILL.as_bytes()), ("notes.txt", b"x")])).unwrap().files.len(), 1);
    let lone = read(SKILL.as_bytes()).unwrap();
    assert!(lone.files.is_empty() && lone.description.starts_with("Implement"));
    // A folded description reads as one line.
    let folded = "---\nname: x\ndescription: >\n  two\n  lines\n---\nbody";
    assert_eq!(read(folded.as_bytes()).unwrap().description, "two lines");
}

#[test]
fn packages_that_could_harm_or_mislead_are_refused() {
    let refused = |bytes: Vec<u8>| read(&bytes).unwrap_err();
    assert!(refused(zip(&[("../SKILL.md", SKILL.as_bytes())])).contains("outside"));
    assert!(refused(zip(&[("a/SKILL.md", SKILL.as_bytes()), ("b/x.md", b"x")])).contains("one folder"));
    assert!(refused(zip(&[("README.md", b"x")])).contains("SKILL.md"));
    assert!(refused(zip(&[("SKILL.md", b"no header")])).contains("header"));
    assert!(refused(zip(&[("SKILL.md", b"---\nname: x\n---\nbody")])).contains("description"));
    assert!(refused(zip(&[("SKILL.md", SKILL.as_bytes()), ("figcraft.connect.json", b"{}")])).contains("connect"));
    assert!(refused(vec![b'x'; crate::skill::MAX_PACKAGE_BYTES + 1]).contains("at most"));
    let many: Vec<(String, Vec<u8>)> = (0..=MAX_FILES).map(|i| (format!("f{i}.md"), b"x".to_vec())).collect();
    let mut files: Vec<(&str, &[u8])> = many.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    files.push(("SKILL.md", SKILL.as_bytes()));
    assert!(refused(zip(&files)).contains("at most"));
    // A small file that expands past what a skill may take is refused while it is read.
    let bomb = vec![b'a'; (crate::skill::MAX_EXPANDED_BYTES + 1) as usize];
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("SKILL.md", opts).unwrap();
        z.write_all(SKILL.as_bytes()).unwrap();
        z.start_file("big.md", opts).unwrap();
        z.write_all(&bomb).unwrap();
        z.finish().unwrap();
    }
    let bytes = buf.into_inner();
    assert!(bytes.len() < crate::skill::MAX_PACKAGE_BYTES);
    assert!(read(&bytes).is_err());
}

/// A folder's files packed in one top folder read back as the same skill, nested references
/// included; a folder with too many files, or without a SKILL.md, isn't packed.
#[test]
fn a_packed_folder_reads_back_and_limits_hold() {
    let files = vec![("SKILL.md".to_string(), SKILL.as_bytes().to_vec()), ("references/api/tokens.md".to_string(), b"# Tokens".to_vec())];
    let s = read(&crate::skill::pack("nuxt", &files).unwrap()).unwrap();
    assert_eq!(s.name, "Nuxt frontend");
    assert_eq!(s.files, [("references/api/tokens.md".to_string(), "# Tokens".to_string())]);

    let many: Vec<(String, Vec<u8>)> = (0..=MAX_FILES).map(|i| (format!("r/{i}.md"), b"x".to_vec())).chain(files.clone()).collect();
    assert!(crate::skill::pack("nuxt", &many).unwrap_err().contains("at most"));
    assert!(crate::skill::pack("nuxt", &files[1..]).is_err(), "no SKILL.md");
    assert!(crate::skill::pack("nuxt", &[("../x.md".to_string(), b"x".to_vec())]).is_err(), "a path outside the folder");
}
