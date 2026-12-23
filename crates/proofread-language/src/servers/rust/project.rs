//! The project file that rust-analyzer reads in place of asking Cargo: the
//! crates of the tree, their dependencies and what those hand on, which is
//! about a seventh of all dependencies and a quarter of the memory.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{reexports, shared};
use crate::servers::files;

/// What `cargo metadata` says, as far as it is used.
#[derive(Deserialize)]
pub(super) struct Metadata {
    packages: Vec<RawPackage>,
    /// Not there with `--no-deps`.
    resolve: Option<Resolve>,
}

#[derive(Deserialize)]
struct RawPackage {
    id: String,
    name: String,
    version: String,
    manifest_path: PathBuf,
    targets: Vec<Target>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
    src_path: PathBuf,
    edition: String,
}

#[derive(Deserialize)]
struct Dependency {
    rename: Option<String>,
    kind: Option<String>,
    path: Option<PathBuf>,
    #[serde(default)]
    features: Vec<String>,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<NodeDependency>,
    #[serde(default)]
    features: Vec<String>,
}

#[derive(Deserialize)]
struct NodeDependency {
    name: String,
    pkg: String,
    #[serde(default)]
    dep_kinds: Vec<DependencyKind>,
}

#[derive(Deserialize)]
struct DependencyKind {
    kind: Option<String>,
}

struct Package {
    folder: PathBuf,
    name: String,
    version: String,
    targets: Vec<Target>,
    features: BTreeSet<String>,
    links: BTreeMap<(PathBuf, String), Kinds>,
    is_local: bool,
}

#[derive(Clone, Copy, Default)]
struct Kinds {
    normal: bool,
    dev: bool,
    build: bool,
}

impl Kinds {
    fn add(&mut self, kind: Option<&str>) {
        match kind {
            None | Some("normal") => self.normal = true,
            Some("dev") => self.dev = true,
            Some(_) => self.build = true,
        }
    }
}

impl Target {
    fn is_library(&self) -> bool {
        self.kind.iter().any(|kind| {
            matches!(
                kind.as_str(),
                "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro"
            )
        })
    }

    fn is(&self, kind: &str) -> bool {
        self.kind.iter().any(|own| own == kind)
    }

    fn crate_name(&self) -> String {
        self.name.replace('-', "_")
    }
}

/// The packages of all workspaces of a tree, by their manifests: a package that
/// two workspaces use is one crate, or its uses would be told apart.
pub(super) struct Packages {
    tree: PathBuf,
    /// The folders that dependencies may be in.
    sources: Vec<PathBuf>,
    by_manifest: BTreeMap<PathBuf, Package>,
}

pub(super) struct Project {
    pub(super) file: Value,
    /// The folders of the dependencies in it, with what they are called.
    pub(super) outside: Vec<(PathBuf, String)>,
}

impl Packages {
    pub(super) fn new(tree: PathBuf, sources: Vec<PathBuf>) -> Self {
        Self {
            tree,
            sources,
            by_manifest: BTreeMap::new(),
        }
    }

    /// Whether the package of this manifest has been read.
    pub(super) fn has(&self, manifest: &Path) -> bool {
        self.by_manifest.contains_key(manifest)
    }

    pub(super) fn add(&mut self, metadata: Metadata) {
        let manifests: BTreeMap<String, PathBuf> = metadata
            .packages
            .iter()
            .map(|package| (package.id.clone(), files::plain(&package.manifest_path)))
            .collect();
        let mut nodes: BTreeMap<String, Node> = metadata
            .resolve
            .into_iter()
            .flat_map(|resolve| resolve.nodes)
            .map(|node| (node.id.clone(), node))
            .collect();
        let asked = if nodes.is_empty() {
            features_asked_for(&metadata.packages)
        } else {
            BTreeMap::new()
        };
        let libraries: BTreeMap<PathBuf, String> = metadata
            .packages
            .iter()
            .filter_map(|package| {
                let library = package.targets.iter().find(|target| target.is_library())?;
                Some((
                    files::plain(package.manifest_path.parent()?),
                    library.crate_name(),
                ))
            })
            .collect();
        for raw in metadata.packages {
            let manifest = files::plain(&raw.manifest_path);
            let Some(folder) = manifest.parent().map(Path::to_owned) else {
                continue;
            };
            let is_local = folder.starts_with(&self.tree);
            if !is_local && !self.sources.iter().any(|root| folder.starts_with(root)) {
                continue;
            }
            // A manifest may name any file as its source.
            let inside = if is_local { &self.tree } else { &folder };
            let targets = raw
                .targets
                .iter()
                .cloned()
                .map(|mut target| {
                    target.src_path = files::plain(&target.src_path);
                    target
                })
                .filter(|target| target.src_path.starts_with(inside))
                .collect();
            let mut links: BTreeMap<(PathBuf, String), Kinds> = BTreeMap::new();
            let features = match nodes.remove(&raw.id) {
                Some(node) => {
                    for dependency in node.deps {
                        let Some(to) = manifests.get(&dependency.pkg) else {
                            continue;
                        };
                        let kinds = links.entry((to.clone(), dependency.name)).or_default();
                        for kind in &dependency.dep_kinds {
                            kinds.add(kind.kind.as_deref());
                        }
                        if dependency.dep_kinds.is_empty() {
                            kinds.normal = true;
                        }
                    }
                    node.features.into_iter().collect()
                }
                None => {
                    for dependency in &raw.dependencies {
                        let Some(to) = dependency.path.as_deref().map(files::plain) else {
                            continue;
                        };
                        let Some(library) = libraries.get(&to) else {
                            continue;
                        };
                        let name = dependency
                            .rename
                            .as_ref()
                            .map_or_else(|| library.clone(), |name| name.replace('-', "_"));
                        links
                            .entry((to.join("Cargo.toml"), name))
                            .or_default()
                            .add(dependency.kind.as_deref());
                    }
                    enabled(&raw, asked.get(&folder))
                }
            };
            match self.by_manifest.get_mut(&manifest) {
                Some(package) => {
                    package.features.extend(features);
                    for (link, kinds) in links {
                        let known = package.links.entry(link).or_default();
                        known.normal |= kinds.normal;
                        known.dev |= kinds.dev;
                        known.build |= kinds.build;
                    }
                }
                None => {
                    self.by_manifest.insert(
                        manifest,
                        Package {
                            folder,
                            name: raw.name,
                            version: raw.version,
                            targets,
                            features,
                            links,
                            is_local,
                        },
                    );
                }
            }
        }
    }

    /// The files of the tree that are part of several crates of a package.
    pub(super) fn shared(&self) -> Vec<String> {
        let mut shared: Vec<String> = self
            .by_manifest
            .values()
            .filter(|package| package.is_local)
            .flat_map(|package| {
                let roots = package.targets.iter().map(|it| it.src_path.as_path());
                shared::files_of_several(&self.tree, roots)
            })
            .filter_map(|path| {
                let path = path.strip_prefix(&self.tree).ok()?.to_str()?;
                Some(path.replace(std::path::MAIN_SEPARATOR, "/"))
            })
            .collect();
        shared.sort();
        shared
    }

    /// The local packages, what they depend on, and what that hands on.
    fn wanted(&self) -> BTreeSet<&Path> {
        let mut wanted: BTreeSet<&Path> = BTreeSet::new();
        let mut open: Vec<&Path> = Vec::new();
        for (manifest, package) in &self.by_manifest {
            if package.is_local {
                wanted.insert(manifest);
                for ((to, _), kinds) in &package.links {
                    if kinds.normal || kinds.dev {
                        open.push(to);
                    }
                }
            }
        }
        while let Some(manifest) = open.pop() {
            let Some((manifest, package)) = self.by_manifest.get_key_value(manifest) else {
                continue;
            };
            if !wanted.insert(manifest) {
                continue;
            }
            let Some(sources) = package
                .library()
                .and_then(|library| library.src_path.parent())
            else {
                continue;
            };
            let known = package
                .links
                .keys()
                .map(|(_, name)| name.as_str())
                .collect();
            let handed_on = reexports::handed_on(sources, &known);
            open.extend(
                package
                    .links
                    .keys()
                    .filter(|(_, name)| handed_on.contains(name.as_str()))
                    .map(|(to, _)| to.as_path()),
            );
        }
        wanted
    }

    pub(super) fn project(
        &self,
        cfg: &[String],
        sysroot: Option<&Path>,
        library_source: Option<&Path>,
    ) -> Project {
        let mut kept: Vec<(&Path, &Package)> = self
            .wanted()
            .into_iter()
            .map(|manifest| (manifest, &self.by_manifest[manifest]))
            .collect();
        kept.sort_by_key(|(manifest, package)| (!package.is_local, &package.name, *manifest));

        let mut crates = Vec::new();
        let mut libraries = BTreeMap::new();
        for (manifest, package) in &kept {
            for target in &package.targets {
                let is_library = target.is_library();
                if !is_library && !package.is_local {
                    continue;
                }
                if is_library {
                    if libraries.contains_key(manifest) {
                        continue;
                    }
                    libraries.insert(*manifest, crates.len());
                }
                crates.push(Crate {
                    manifest,
                    package,
                    target,
                    is_library,
                    links: Vec::new(),
                });
            }
        }
        link(&mut crates, &libraries);

        let mut file = json!({
            "crates": crates.iter().map(|one| one.value(cfg)).collect::<Vec<_>>(),
        });
        for (name, path) in [("sysroot", sysroot), ("sysroot_src", library_source)] {
            if let Some(path) = path {
                file[name] = json!(path);
            }
        }
        let outside = kept
            .iter()
            .filter(|(_, package)| !package.is_local)
            .map(|(_, package)| {
                let label = format!("{} {}/", package.name, package.version);
                (package.folder.clone(), label)
            })
            .collect();
        Project { file, outside }
    }
}

impl Package {
    fn library(&self) -> Option<&Target> {
        self.targets.iter().find(|target| target.is_library())
    }
}

struct Crate<'a> {
    manifest: &'a Path,
    package: &'a Package,
    target: &'a Target,
    is_library: bool,
    links: Vec<(usize, String)>,
}

/// Links the crates. A library whose tests use a crate that uses the library
/// would make a circle, which Cargo allows and rust-analyzer does not: that one
/// link is left out.
fn link(crates: &mut [Crate<'_>], libraries: &BTreeMap<&Path, usize>) {
    let mut circles = Vec::new();
    for at in 0..crates.len() {
        let one = &crates[at];
        let own = libraries.get(one.manifest).copied();
        let mut links = Vec::new();
        if let Some(own) = own.filter(|_| !one.is_library && !one.target.is("custom-build")) {
            links.push((own, crates[own].target.crate_name()));
        }
        for ((to, name), kinds) in &one.package.links {
            let Some(&to) = libraries.get(to.as_path()) else {
                continue;
            };
            if to == at {
                continue;
            }
            if one.target.is("custom-build") {
                if kinds.build {
                    links.push((to, name.clone()));
                }
            } else if kinds.normal || (kinds.dev && one.package.is_local) {
                if one.is_library && one.package.is_local {
                    // Only a link from here can close a circle.
                    circles.push((!kinds.normal, at, to, name.clone()));
                } else {
                    links.push((to, name.clone()));
                }
            }
        }
        crates[at].links = links;
    }
    // The links a crate cannot do without go first.
    circles.sort_by_key(|(is_dev, at, ..)| (*is_dev, *at));
    for (_, from, to, name) in circles {
        if !reaches(crates, to, from) {
            crates[from].links.push((to, name));
        }
    }
}

fn reaches(crates: &[Crate<'_>], from: usize, to: usize) -> bool {
    let mut seen = vec![false; crates.len()];
    let mut open = vec![from];
    while let Some(at) = open.pop() {
        if at == to {
            return true;
        }
        if !std::mem::replace(&mut seen[at], true) {
            open.extend(crates[at].links.iter().map(|(next, _)| *next));
        }
    }
    false
}

impl Crate<'_> {
    fn value(&self, cfg: &[String]) -> Value {
        let folder = &self.package.folder;
        let local = self.package.is_local;
        let mut cfg: Vec<String> = cfg.to_vec();
        if local {
            cfg.push("test".to_owned());
        }
        cfg.extend(
            self.package
                .features
                .iter()
                // One that is not a word makes the whole file unreadable.
                .filter(|feature| !feature.contains(['"', '\\']))
                .map(|feature| format!("feature=\"{feature}\"")),
        );
        let mut include = vec![folder.clone()];
        if let Some(sources) = self.target.src_path.parent()
            && !sources.starts_with(folder)
        {
            include.push(sources.to_owned());
        }
        let left_out: &[&str] = if local {
            &["target", ".git", "node_modules"]
        } else {
            &["target", ".git", "tests", "examples", "benches"]
        };
        let edition = match self.target.edition.as_str() {
            known @ ("2015" | "2018" | "2021" | "2024") => known,
            _ => "2024",
        };
        json!({
            "display_name": self.target.crate_name(),
            "root_module": self.target.src_path,
            "edition": edition,
            "deps": self
                .links
                .iter()
                .map(|(to, name)| json!({ "crate": to, "name": name }))
                .collect::<Vec<_>>(),
            "cfg": cfg,
            "is_workspace_member": local,
            "is_proc_macro": self.target.is("proc-macro"),
            "env": {
                "CARGO_MANIFEST_DIR": folder,
                "CARGO_PKG_NAME": self.package.name,
                "CARGO_PKG_VERSION": self.package.version,
                "CARGO_CRATE_NAME": self.target.crate_name(),
            },
            "source": {
                "include_dirs": include,
                "exclude_dirs": left_out
                    .iter()
                    .map(|name| folder.join(name))
                    .filter(|left_out| !self.target.src_path.starts_with(left_out))
                    .collect::<Vec<_>>(),
            },
        })
    }
}

/// The features that the packages ask of each other, by the asked one's folder.
fn features_asked_for(packages: &[RawPackage]) -> BTreeMap<PathBuf, BTreeSet<String>> {
    let mut asked: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    for dependency in packages.iter().flat_map(|package| &package.dependencies) {
        if let Some(path) = &dependency.path {
            asked
                .entry(files::plain(path))
                .or_default()
                .extend(dependency.features.iter().cloned());
        }
    }
    asked
}

/// The default features, those asked for, and what they turn on.
fn enabled(package: &RawPackage, asked: Option<&BTreeSet<String>>) -> BTreeSet<String> {
    let mut enabled = BTreeSet::new();
    let mut open: Vec<&str> = vec!["default"];
    open.extend(asked.into_iter().flatten().map(String::as_str));
    while let Some(feature) = open.pop() {
        let Some(also) = package.features.get(feature) else {
            continue;
        };
        if enabled.insert(feature.to_owned()) {
            open.extend(also.iter().map(String::as_str));
        }
    }
    enabled
}

#[cfg(test)]
mod tests;
