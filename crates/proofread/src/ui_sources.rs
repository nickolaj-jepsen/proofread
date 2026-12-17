use std::path::{Path, PathBuf};

const ROOTS: [&str; 10] = [
    "proofread",
    "proofread-theme",
    "proofread-clock",
    "proofread-keys",
    "proofread-ui-discussion",
    "proofread-ui-findings",
    "proofread-ui-reader",
    "proofread-ui-repositories",
    "proofread-ui-text",
    // The extension host draws the plugin approval sheet and the plugin slot.
    "proofread-extensions",
];

const NOT_UI: [(&str, &str); 1] = [(
    "proofread-app",
    "the desktop entry point: it runs the window `proofread` composes and draws nothing",
)];

pub(crate) fn files() -> Vec<PathBuf> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates directory");
    assert!(
        links_gpui_kit(&manifest(&crates.join("proofread"))),
        "the manifest reading no longer sees this crate's own gpui-kit"
    );
    for (name, _) in NOT_UI {
        assert!(
            crates.join(name).join("Cargo.toml").is_file(),
            "{name} in ui_sources::NOT_UI is not a crate"
        );
    }
    let mut unlisted = Vec::new();
    for entry in std::fs::read_dir(crates).expect("a readable crates directory") {
        let dir = entry.expect("an entry").path();
        if !dir.join("Cargo.toml").is_file() {
            continue;
        }
        let name = dir
            .file_name()
            .expect("a crate directory name")
            .to_string_lossy()
            .into_owned();
        let listed =
            ROOTS.contains(&name.as_str()) || NOT_UI.iter().any(|(not_ui, _)| *not_ui == name);
        if !listed && links_gpui_kit(&manifest(&dir)) {
            unlisted.push(name);
        }
    }
    assert!(
        unlisted.is_empty(),
        "crates linking gpui-kit missing from ui_sources::ROOTS and NOT_UI: {unlisted:?}"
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

fn manifest(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("Cargo.toml")).expect("a readable crate manifest")
}

fn links_gpui_kit(manifest: &str) -> bool {
    let mut normal = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let header = header.trim_end_matches(']').trim();
            if header == "dependencies.gpui-kit" || header.ends_with(".dependencies.gpui-kit") {
                return true;
            }
            normal = header == "dependencies" || header.ends_with(".dependencies");
            continue;
        }
        let named = line
            .strip_prefix("gpui-kit")
            .is_some_and(|rest| rest.trim_start().starts_with(['=', '.']));
        if normal && (named || line.contains("package = \"gpui-kit\"")) {
            return true;
        }
    }
    false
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

#[test]
fn a_crate_linking_gpui_kit_is_seen_however_its_manifest_names_it() {
    for linking in [
        "[dependencies]\ngpui-kit.workspace = true\n",
        "[dependencies]\nkit = { package = \"gpui-kit\", version = \"=0.11.0\" }\n",
        "[target.'cfg(unix)'.dependencies]\ngpui-kit = \"=0.11.0\"\n",
        "[dependencies.gpui-kit]\nworkspace = true\n",
    ] {
        assert!(links_gpui_kit(linking), "{linking}");
    }
    for not_linking in [
        "[dependencies]\ngpui-kit-extra = \"1\"\n# gpui-kit = \"1\"\n",
        "[dev-dependencies]\ngpui-kit = { workspace = true }\n",
    ] {
        assert!(!links_gpui_kit(not_linking), "{not_linking}");
    }
}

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
