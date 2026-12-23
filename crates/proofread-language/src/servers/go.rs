use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::environment::{Variables, guarded, own_folder, sections, writable};
use super::programs::{existing, folder, needed_by, on_path, run, variable};
use super::{Launch, Readiness, Workshop, files, listed};
use crate::{Failure, Language};

const MANIFEST_LIMIT: u64 = 1 << 20;

pub(super) fn prepare(workshop: &Workshop<'_>) -> Result<Launch, Failure> {
    let missing = |sought: &str| Failure::NoServer {
        language: Language::Go,
        sought: sought.to_owned(),
    };
    let mut environment = guarded(workshop).map_err(Failure::Other)?;
    // The compiler's cache holds what a first start spends most of its time and
    // memory on, so it outlives this server.
    let caches = [
        ("GOCACHE", workshop.kept.join("go-build")),
        ("GOPLSCACHE", workshop.kept.join("gopls")),
    ];
    for (name, folder) in &caches {
        fs::create_dir_all(folder).map_err(|error| {
            Failure::Other(format!("{} could not be made: {error}", folder.display()))
        })?;
        environment.insert((*name).into(), folder.into());
    }
    let modules = modules(workshop);
    if let Some(modules) = &modules {
        environment.insert("GOMODCACHE".into(), modules.into());
    }
    let vendored = workshop.tree.join("vendor/modules.txt").is_file();
    for (name, value) in [
        (
            "GOFLAGS",
            if vendored {
                "-mod=vendor"
            } else {
                "-mod=readonly"
            },
        ),
        ("GOPROXY", "off"),
        ("GOSUMDB", "off"),
        // Or `go.mod` names a toolchain to download and run.
        ("GOTOOLCHAIN", "local"),
        ("GOENV", "off"),
        ("CGO_ENABLED", "0"),
        ("GO111MODULE", "on"),
    ] {
        environment.insert(name.into(), value.into());
    }
    let telemetry = own_folder(workshop).join("config/go/telemetry");
    // Not being able to turn it off only means that it counts in this folder.
    let _ = fs::create_dir_all(&telemetry).and_then(|()| fs::write(telemetry.join("mode"), "off"));

    let candidates = match workshop.program {
        Some(program) => vec![program.to_owned()],
        None => on_path("gopls", workshop.environment),
    };
    let program = candidates
        .into_iter()
        .find(|program| answers(workshop, program, &environment))
        .ok_or_else(|| missing("gopls"))?;
    let (go, root) = on_path("go", workshop.environment)
        .into_iter()
        .find_map(|go| {
            let root = root(workshop, &go, &environment)?;
            Some((go, root))
        })
        .ok_or_else(|| missing("go"))?;
    environment.insert("GOROOT".into(), root.clone().into());

    let mut notes = Vec::new();
    if !vendored {
        let absent = absent_modules(workshop.tree, modules.as_deref());
        if !absent.is_empty() {
            notes.push(format!(
                "Names from Go modules that are not downloaded are missing: {}.",
                listed(&absent)
            ));
        }
    }
    let mut readable = needed_by(&program, workshop.environment);
    readable.extend(needed_by(&go, workshop.environment));
    readable.push(root.clone());
    readable.extend(modules.clone());
    let mut writable = writable(workshop);
    writable.extend(caches.into_iter().map(|(_, folder)| folder));
    let mut outside = vec![(root.join("src"), "std/".to_owned())];
    // Below it a path begins with `module@version`.
    outside.extend(modules.map(|modules| (modules, String::new())));
    let settings = json!({ "vulncheck": "Off" });
    let mut asked = sections(&json!({ "gopls": settings.clone() }));
    asked.insert(String::new(), settings.clone());
    Ok(Launch {
        program,
        arguments: vec!["serve".into()],
        environment,
        initialization: settings,
        settings: asked,
        readiness: Readiness::Progress,
        readable: existing(readable),
        writable,
        outside,
        open: Vec::new(),
        shared: Vec::new(),
        notes,
    })
}

fn answers(workshop: &Workshop<'_>, program: &Path, environment: &Variables) -> bool {
    run(workshop, program, &["version".into()], environment, &[])
        .is_ok_and(|output| output.status.success())
}

fn root(workshop: &Workshop<'_>, go: &Path, environment: &Variables) -> Option<PathBuf> {
    let arguments: [OsString; 2] = ["env".into(), "GOROOT".into()];
    let output = run(workshop, go, &arguments, environment, &[]).ok()?;
    let root = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    (output.status.success() && root.is_absolute()).then_some(root)
}

fn modules(workshop: &Workshop<'_>) -> Option<PathBuf> {
    if let Some(modules) = variable(workshop.environment, "GOMODCACHE") {
        return Some(PathBuf::from(modules)).filter(|folder| folder.is_absolute());
    }
    let path = match variable(workshop.environment, "GOPATH") {
        Some(path) => std::env::split_paths(path).next()?,
        None => folder(workshop.environment, "GOPATH", "go")?,
    };
    path.is_absolute().then(|| path.join("pkg/mod"))
}

/// The modules that the tree asks for itself and that are not on this computer.
fn absent_modules(tree: &Path, cache: Option<&Path>) -> Vec<String> {
    let manifests = files::find(tree, |name| name == "go.mod");
    let mut absent: Vec<String> = manifests
        .iter()
        .filter_map(|manifest| files::text(&tree.join(manifest), MANIFEST_LIMIT))
        .flat_map(|text| required(&text))
        .filter(|(module, version)| {
            let folder = format!("{}@{}", escaped(module), escaped(version));
            cache.is_none_or(|cache| !cache.join(folder).is_dir())
        })
        .map(|(module, _)| module)
        .collect();
    absent.sort();
    absent.dedup();
    absent
}

/// The direct requirements of a `go.mod`, as module and version, without those
/// that it replaces with something else.
fn required(text: &str) -> Vec<(String, String)> {
    let mut required = Vec::new();
    let mut replaced = Vec::new();
    let mut block = String::new();
    for line in text.lines() {
        let (line, comment) = line.split_once("//").unwrap_or((line, ""));
        let mut words: Vec<&str> = line.split_whitespace().collect();
        if words.last() == Some(&"(") {
            block = words[0].to_owned();
            continue;
        }
        if words.first() == Some(&")") {
            block.clear();
            continue;
        }
        let kind = if block.is_empty() && !words.is_empty() {
            words.remove(0)
        } else {
            block.as_str()
        };
        match (kind, words.as_slice()) {
            ("require", [module, version]) if comment.trim() != "indirect" => {
                let module = module.trim_matches('"');
                if is_module(module) && is_module(version) {
                    required.push((module.to_owned(), (*version).to_owned()));
                }
            }
            ("replace", [module, ..]) => replaced.push(module.trim_matches('"').to_owned()),
            _ => {}
        }
    }
    required.retain(|(module, _)| !replaced.contains(module));
    required
}

/// Whether it can be part of a path without leading elsewhere.
fn is_module(name: &str) -> bool {
    name.split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.'))
        && name
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || "-._~/+".contains(letter))
}

/// The cache writes a capital letter as `!` and the small one, for disks that do
/// not tell them apart.
fn escaped(name: &str) -> String {
    let mut escaped = String::new();
    for letter in name.chars() {
        if letter.is_ascii_uppercase() {
            escaped.push('!');
        }
        escaped.push(letter.to_ascii_lowercase());
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "
module example.com/x // here

go 1.25

require example.com/One v1.0.0
require (
\tgithub.com/BurntSushi/toml v1.4.0
\tgolang.org/x/text v0.14.0 // indirect
\t../../etc v1.0.0
\t/etc v1.0.0
\texample.com/local v0.0.0
)

replace example.com/local => ../local
";

    #[test]
    fn a_manifest_says_which_modules_it_asks_for_itself() {
        assert_eq!(
            required(MANIFEST),
            [
                ("example.com/One".to_owned(), "v1.0.0".to_owned()),
                ("github.com/BurntSushi/toml".to_owned(), "v1.4.0".to_owned())
            ]
        );
        assert!(required("require (\n(\n)\n)\nrequire\n").is_empty());
    }

    #[test]
    fn modules_that_are_not_downloaded_are_named() {
        let folder = tempfile::tempdir().unwrap();
        let tree = folder.path().join("tree");
        let cache = folder.path().join("cache");
        fs::create_dir_all(&tree).unwrap();
        fs::create_dir_all(cache.join("github.com/!burnt!sushi/toml@v1.4.0")).unwrap();
        fs::write(tree.join("go.mod"), MANIFEST).unwrap();

        assert_eq!(absent_modules(&tree, Some(&cache)), ["example.com/One"]);
        assert_eq!(absent_modules(&tree, None).len(), 2);
    }
}
