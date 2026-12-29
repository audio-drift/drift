//! The documents agents and people are sent to: a link in one of them leads to a file that is there.

use std::path::{Path, PathBuf};

/// The Markdown files right in `dir`.
fn markdown(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    entries.map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|e| e == "md")).collect()
}

/// Where the links `[text](target)` lead, without the part after `#`; web links and links
/// within the same file are left out.
fn links(text: &str) -> Vec<&str> {
    text.split("](")
        .skip(1)
        .filter_map(|rest| rest.split([')', ' ', '#']).next())
        .filter(|link| !link.is_empty() && !link.contains(':'))
        .collect()
}

#[test]
fn finds_links() {
    let text = "[a](one.md) [b](two.md#part) [c](https://example.com) [d](#here) ![e](three.png \"title\")";
    assert_eq!(links(text), ["one.md", "two.md", "three.png"]);
}

#[test]
fn links_lead_to_files() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = markdown(&root);
    files.extend(markdown(&root.join("architecture")));
    files.extend(markdown(&root.join(".claude/agents")));
    for skill in std::fs::read_dir(root.join(".claude/skills")).unwrap() {
        files.extend(markdown(&skill.unwrap().path()));
    }
    assert!(files.iter().any(|file| file.ends_with("CLAUDE.md")));

    let mut broken = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for link in links(&text) {
            if !file.parent().unwrap().join(link).exists() {
                broken.push(format!("{}: {link}", file.strip_prefix(&root).unwrap().display()));
            }
        }
    }
    assert!(broken.is_empty(), "links to nothing:\n{}", broken.join("\n"));
}
