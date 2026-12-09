//! The sources of the interface, for the tests that read its code.
//!
//! The window's own crate and every crate split out of it that draws, reads a
//! key or words a time are one interface: a scan that read only this crate
//! would pass a literal key or a misspelt command id in a split-out one unseen.
//! The list is checked, so a renamed root or a new `proofread-ui-*` crate left
//! off it fails every scan instead of shrinking it.

use std::path::{Path, PathBuf};

/// The crates whose `src` holds part of the interface, by directory name
/// beside this crate's.
const ROOTS: [&str; 6] = [
    "proofread",
    "proofread-theme",
    "proofread-clock",
    "proofread-keys",
    "proofread-ui-discussion",
    "proofread-ui-repositories",
];

/// Every Rust source file of the interface. Panics when a listed root is not
/// a directory holding a `.rs` file, or a `proofread-ui-*` crate is not listed.
pub(crate) fn files() -> Vec<PathBuf> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates directory");
    let unlisted: Vec<String> = std::fs::read_dir(crates)
        .expect("a readable crates directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with("proofread-ui-") && !ROOTS.contains(&name.as_str()))
        .collect();
    assert!(
        unlisted.is_empty(),
        "UI crates missing from ui_sources::ROOTS: {unlisted:?}"
    );
    let mut files = Vec::new();
    for root in ROOTS {
        let src = crates.join(root).join("src");
        assert!(src.is_dir(), "{} is not a directory", src.display());
        let before = files.len();
        walk(&src, &mut files);
        assert!(files.len() > before, "{} holds no .rs file", src.display());
    }
    files
}

fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a readable source directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            walk(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// A key the interface shows is read from the keymap. A keystroke parsed
/// from a literal, or a tooltip that spells "· press <key>", is a second
/// copy that stays behind when the key is rebound. The panes split into
/// their own crates are part of the interface too.
#[test]
fn no_key_shown_in_the_interface_is_a_literal() {
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui_sources.rs");
    let mut offenders = Vec::new();
    for file in files().into_iter().filter(|file| *file != own) {
        let text = std::fs::read_to_string(&file).expect("a readable source file");
        for (number, line) in text.lines().enumerate() {
            let code = line.trim_start();
            if code.starts_with("//") {
                continue;
            }
            if code.contains("Keystroke::parse(") || code.contains("· press ") {
                offenders.push(format!("{}:{}: {code}", file.display(), number + 1));
            }
        }
    }
    assert!(offenders.is_empty(), "{offenders:#?}");
}
