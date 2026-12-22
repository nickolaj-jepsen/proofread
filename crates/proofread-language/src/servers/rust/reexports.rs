//! Which dependencies a crate hands on with `pub use`. A type that comes to the
//! workspace that way is only understood when its own crate is read too.

use std::collections::BTreeSet;
use std::path::Path;

use crate::servers::files;

const FILE_LIMIT: u64 = 4 << 20;

/// Those of `known` that the sources below `folder` hand on.
pub(super) fn handed_on<'a>(folder: &Path, known: &BTreeSet<&'a str>) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::new();
    if known.is_empty() {
        return found;
    }
    for path in files::find(folder, |name| name.ends_with(".rs")) {
        if found.len() == known.len() {
            break;
        }
        let Some(text) = files::text(&folder.join(path), FILE_LIMIT) else {
            continue;
        };
        for name in names(&text) {
            if let Some(name) = known.get(name) {
                found.insert(*name);
            }
        }
    }
    found
}

/// The first names of the paths in `pub use` and `pub extern crate`. It reads
/// text, not Rust, so one in a comment counts, which costs a crate too many.
fn names(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("pub ") {
        rest = rest[at + 4..].trim_start();
        if let Some(path) = rest.strip_prefix("use ") {
            match path.trim_start().strip_prefix('{') {
                Some(list) => names.extend(first_names(list)),
                None => names.extend(first_name(path)),
            }
        } else if let Some(name) = rest.strip_prefix("extern crate ") {
            names.extend(first_name(name));
        }
    }
    names
}

fn first_name(path: &str) -> Option<&str> {
    let path = path.trim_start();
    let path = path.strip_prefix("::").unwrap_or(path);
    let end = path
        .find(|letter: char| !letter.is_alphanumeric() && letter != '_')
        .unwrap_or(path.len());
    (end > 0).then(|| &path[..end])
}

fn first_names(list: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    for (at, letter) in list.char_indices() {
        match letter {
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            '}' | ';' => {
                names.extend(first_name(&list[start..at]));
                break;
            }
            ',' if depth == 0 => {
                names.extend(first_name(&list[start..at]));
                start = at + 1;
            }
            _ => {}
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crates_that_are_handed_on_are_named() {
        let text = "
            pub use gpui::{App, Window};
            pub use ::bytes;
            pub use http as web;
            use private::Thing;
            pub(crate) use inner::Thing;
            #[doc(inline)]
            pub   use {serde::{de, ser}, serde_json as json, };
            pub extern crate libc;
            pub use
        ";

        assert_eq!(
            names(text),
            ["gpui", "bytes", "http", "serde", "serde_json", "libc"]
        );
    }

    #[test]
    fn only_dependencies_count_and_only_the_sources_are_read() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("deep")).unwrap();
        std::fs::write(folder.path().join("lib.rs"), "pub use self::deep::X;").unwrap();
        std::fs::write(folder.path().join("deep/mod.rs"), "pub use bytes::X;").unwrap();
        std::fs::write(folder.path().join("deep/notes.md"), "pub use http::X;").unwrap();
        let known = BTreeSet::from(["bytes", "http"]);

        assert_eq!(handed_on(folder.path(), &known), BTreeSet::from(["bytes"]));
    }
}
