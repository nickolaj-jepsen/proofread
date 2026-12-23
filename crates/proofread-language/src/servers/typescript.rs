use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::environment::{Variables, guarded, sections, writable};
use super::programs::{existing, needed_by, on_path, stem, version};
use super::{Launch, Readiness, Workshop, files, listed};
use crate::{Failure, Language};

mod packages;
mod projects;

/// None is looked for in a `node_modules` folder of the tree: that would be a
/// program of the branch.
const NAMES: [&str; 4] = ["tsc", "tsgo", "vtsls", "typescript-language-server"];

struct Server {
    program: PathBuf,
    arguments: Vec<&'static str>,
    options: Value,
    /// Where its `lib.d.ts` is.
    library: Option<PathBuf>,
}

pub(super) fn prepare(workshop: &Workshop<'_>) -> Result<Launch, Failure> {
    let environment = guarded(workshop).map_err(Failure::Other)?;
    let server = match workshop.program {
        Some(program) => server(workshop, program, &environment),
        None => NAMES
            .iter()
            .flat_map(|name| on_path(name, workshop.environment))
            .find_map(|program| server(workshop, &program, &environment)),
    }
    .ok_or_else(|| Failure::NoServer {
        language: Language::TypeScript,
        sought: "tsc 7, tsgo, vtsls or typescript-language-server".to_owned(),
    })?;

    let found = files::find(workshop.tree, |name| {
        matches!(name, "package.json" | "pnpm-workspace.yaml")
            || projects::is_config(name)
            || projects::is_source(name)
    });
    let named = |wanted: fn(&str) -> bool| -> Vec<String> {
        found
            .iter()
            .filter(|path| wanted(path.rsplit('/').next().unwrap_or(path)))
            .cloned()
            .collect()
    };
    let linked = packages::link(
        workshop.tree,
        &named(|name| matches!(name, "package.json" | "pnpm-workspace.yaml")),
    );
    let projects = projects::find(
        workshop.tree,
        &named(projects::is_config),
        &named(projects::is_source),
    );
    let mut notes = Vec::new();
    if linked.has_dependencies {
        notes.push("Types from npm packages are missing: they are not installed.".to_owned());
    }
    if !linked.built.is_empty() {
        notes.push(format!(
            "Uses of these packages by others may be missing, because what they export is only \
             there after a build: {}.",
            listed(&linked.built)
        ));
    }
    if !linked.unlinked.is_empty() {
        notes.push(format!(
            "Uses of these packages by others may be missing, because they could not be linked: \
             {}.",
            listed(&linked.unlinked)
        ));
    }
    if projects.left_out > 0 {
        notes.push(format!(
            "{} of the TypeScript projects were not read.",
            projects.left_out
        ));
    }

    let mut readable = needed_by(&server.program, workshop.environment);
    readable.extend(server.library.clone());
    Ok(Launch {
        program: server.program,
        arguments: server.arguments.into_iter().map(Into::into).collect(),
        environment,
        settings: sections(&server.options),
        initialization: server.options,
        readiness: Readiness::Answers,
        readable: existing(readable),
        writable: writable(workshop),
        outside: server
            .library
            .map(|library| (library, "typescript/".to_owned()))
            .into_iter()
            .collect(),
        open: projects.open,
        shared: Vec::new(),
        notes,
    })
}

/// How a program is used as a server, or nothing where it cannot be.
fn server(workshop: &Workshop<'_>, program: &Path, environment: &Variables) -> Option<Server> {
    let real = program.canonicalize().ok()?;
    let name = stem(program);
    // The small server for syntax would answer first, with the uses of one file.
    let tsserver = json!({ "useSyntaxServer": "never" });
    let language = json!({ "tsserver": tsserver, "disableAutomaticTypeAcquisition": true });
    if name.contains("vtsls") {
        version(workshop, program, environment, &[])?;
        return Some(Server {
            program: program.to_owned(),
            arguments: vec!["--stdio"],
            options: json!({
                "typescript": language,
                "javascript": language,
                "vtsls": { "autoUseWorkspaceTsdk": false },
            }),
            library: installed_near(&real).or_else(|| {
                real.ancestors()
                    .map(|folder| folder.join("node_modules/@vtsls/language-service"))
                    .find_map(|service| installed_near(&service.canonicalize().ok()?))
            }),
        });
    }
    if name.contains("typescript-language-server") {
        version(workshop, program, environment, &[])?;
        // It has no TypeScript of its own, and would take the one of the tree.
        let library = installed_near(&real).or_else(|| {
            on_path("tsc", workshop.environment)
                .iter()
                .filter_map(|tsc| tsc.canonicalize().ok())
                .find_map(|tsc| with_server(tsc.parent()?.parent()?.join("lib")))
        })?;
        return Some(Server {
            program: program.to_owned(),
            arguments: vec!["--stdio"],
            options: json!({
                "disableAutomaticTypingAcquisition": true,
                "tsserver": {
                    "path": library.join("tsserver.js"),
                    "useSyntaxServer": "never",
                },
            }),
            library: Some(library),
        });
    }
    let version = version(workshop, program, environment, &[])?;
    if major(&version)? < 7 {
        return None;
    }
    Some(Server {
        program: program.to_owned(),
        arguments: vec!["--lsp", "--stdio"],
        options: json!({ "typescript": language, "javascript": language }),
        library: real
            .parent()
            .filter(|folder| folder.join("lib.d.ts").is_file())
            .map(Path::to_owned),
    })
}

/// The number before the first point of `Version 7.0.2`.
fn major(version: &str) -> Option<u32> {
    let number = version.split_whitespace().last()?;
    number.split('.').next()?.parse().ok()
}

/// The TypeScript that Node finds for a script, looking outwards from it.
fn installed_near(script: &Path) -> Option<PathBuf> {
    script
        .ancestors()
        .find_map(|folder| with_server(folder.join("node_modules/typescript/lib")))
}

fn with_server(library: PathBuf) -> Option<PathBuf> {
    let library = library.canonicalize().ok()?;
    library.join("tsserver.js").is_file().then_some(library)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_read_from_what_the_compiler_says() {
        assert_eq!(major("Version 7.0.2"), Some(7));
        assert_eq!(major("Version 7.1.0-dev.20261201"), Some(7));
        assert_eq!(major("5.9.3"), Some(5));
        assert_eq!(major("This is not the tsc you are looking for"), None);
        assert_eq!(major(""), None);
    }
}
