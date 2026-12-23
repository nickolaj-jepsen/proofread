use std::path::PathBuf;

use serde_json::json;

use super::environment::{guarded, kept_folder, sections, writable};
use super::programs::{existing, needed_by, on_path, stem, version};
use super::{Launch, Readiness, Workshop};
use crate::{Failure, Language};

/// These start the interpreter that the repository's settings or its `.venv`
/// name, which is a program of the branch.
const REFUSED: [&str; 2] = ["pyrefly", "pyright"];

pub(super) fn prepare(workshop: &Workshop<'_>) -> Result<Launch, Failure> {
    let mut environment = guarded(workshop).map_err(Failure::Other)?;
    let candidates = match workshop.program {
        Some(program) => {
            let name = stem(program);
            if REFUSED.iter().any(|refused| name.contains(refused)) {
                return Err(Failure::Other(format!(
                    "{name} is not used: it starts programs that the code under review names. \
                     Choose ty or zuban."
                )));
            }
            vec![program.to_owned()]
        }
        None => ["ty", "zuban"]
            .iter()
            .flat_map(|name| on_path(name, workshop.environment))
            .collect(),
    };
    let program = candidates
        .into_iter()
        .find(|program| version(workshop, program, &environment, &[]).is_some())
        .ok_or_else(|| Failure::NoServer {
            language: Language::Python,
            sought: "ty or zuban".to_owned(),
        })?;
    // Neither needs another program, so no interpreter is there to be found.
    let own = program.parent().map(PathBuf::from).unwrap_or_default();
    environment.insert("PATH".into(), own.into());

    // Ty writes its copy here once it is asked, and a page of it is read again
    // after the server has ended. The folder is made now, because one that is not
    // there is not taken for one that holds dependencies.
    let written = kept_folder(workshop, "cache/ty/vendored/typeshed").map_err(Failure::Other)?;
    environment.insert("XDG_CACHE_HOME".into(), workshop.kept.join("cache").into());
    let real = program.canonicalize().unwrap_or_else(|_| program.clone());
    let installed = typeshed_near(&real);
    let mut readable = needed_by(&program, workshop.environment);
    readable.extend(installed.clone());
    let outside = std::iter::once(written)
        .chain(installed)
        .map(|folder| (folder, "typeshed/".to_owned()))
        .collect();
    Ok(Launch {
        program,
        arguments: vec!["server".into()],
        environment,
        initialization: json!({}),
        settings: sections(&json!({})),
        readiness: Readiness::Answers,
        readable: existing(readable),
        writable: writable(workshop),
        outside,
        open: Vec::new(),
        shared: Vec::new(),
        notes: vec!["Names from installed packages are missing.".to_owned()],
    })
}

/// Zuban keeps its copy in the Python package it is installed as.
fn typeshed_near(program: &std::path::Path) -> Option<PathBuf> {
    let library = program.parent()?.parent()?.join("lib");
    std::fs::read_dir(library)
        .ok()?
        .filter_map(Result::ok)
        .map(|python| {
            python
                .path()
                .join("site-packages/zuban/third_party/typeshed")
        })
        .find(|folder| folder.is_dir())
}
