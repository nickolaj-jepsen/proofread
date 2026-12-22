use std::fs;

use super::*;

/// The places in a recorded answer of Cargo stand for these.
const TREE: &str = "/tree";
const HOME: &str = "/cargo";

/// A package as Cargo describes it, with the targets of a library.
fn package(id: &str, manifest: &str, more: Value) -> Value {
    let (name, version) = id.split_once(' ').unwrap();
    let folder = manifest.strip_suffix("/Cargo.toml").unwrap();
    let mut package = json!({
        "id": id,
        "name": name,
        "version": version,
        "source": null,
        "manifest_path": manifest,
        "dependencies": [],
        "features": {},
        "targets": [{
            "kind": ["lib"],
            "crate_types": ["lib"],
            "name": name.replace('-', "_"),
            "src_path": format!("{folder}/src/lib.rs"),
            "edition": "2021",
            "doc": true,
            "doctest": true,
            "test": true,
        }],
    });
    for (field, value) in more.as_object().unwrap() {
        package[field] = value.clone();
    }
    package
}

fn local(id: &str) -> Value {
    let name = id.split_once(' ').unwrap().0;
    package(id, &format!("{TREE}/{name}/Cargo.toml"), json!({}))
}

fn registry(home: &str, id: &str) -> Value {
    let folder = id.replace(' ', "-");
    let manifest = format!("{home}/registry/src/index/{folder}/Cargo.toml");
    package(id, &manifest, json!({}))
}

fn target(kind: &str, name: &str, path: &str) -> Value {
    json!({ "kind": [kind], "name": name, "src_path": path, "edition": "2024" })
}

/// `links` are `(name, id, kind)`.
fn node(id: &str, links: &[(&str, &str, Option<&str>)]) -> Value {
    json!({
        "id": id,
        "features": [],
        "deps": links
            .iter()
            .map(|(name, to, kind)| json!({
                "name": name, "pkg": to, "dep_kinds": [{ "kind": kind, "target": null }]
            }))
            .collect::<Vec<_>>(),
    })
}

fn metadata(packages: Vec<Value>, nodes: Option<Vec<Value>>) -> Metadata {
    let resolve = nodes.map(|nodes| json!({ "root": null, "nodes": nodes }));
    serde_json::from_value(json!({
        "packages": packages,
        "workspace_members": [],
        "workspace_root": TREE,
        "resolve": resolve,
        "version": 1,
    }))
    .unwrap()
}

fn project_in(home: &str, all: Vec<Metadata>) -> Project {
    let sources = vec![format!("{home}/registry/src").into()];
    let mut packages = Packages::new(TREE.into(), sources);
    for metadata in all {
        packages.add(metadata);
    }
    packages.project(
        &["unix".to_owned()],
        Some(Path::new("/sysroot")),
        Some(Path::new("/library")),
    )
}

fn crates(project: &Project) -> Vec<String> {
    let crates = project.file["crates"].as_array().unwrap();
    crates
        .iter()
        .map(|it| it["display_name"].as_str().unwrap().to_owned())
        .collect()
}

fn find<'a>(project: &'a Project, name: &str) -> &'a Value {
    let crates = project.file["crates"].as_array().unwrap();
    crates.iter().find(|it| it["display_name"] == name).unwrap()
}

/// The links of a crate, each as the name it is used by and the crate's own.
fn links(project: &Project, name: &str) -> Vec<(String, String)> {
    let names = crates(project);
    let mut links: Vec<_> = find(project, name)["deps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|link| {
            let to = usize::try_from(link["crate"].as_u64().unwrap()).unwrap();
            (link["name"].as_str().unwrap().to_owned(), names[to].clone())
        })
        .collect();
    links.sort();
    links
}

fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(one, other)| ((*one).to_owned(), (*other).to_owned()))
        .collect()
}

#[test]
fn dependencies_are_read_as_far_as_they_are_handed_on() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().to_str().unwrap();
    for (crate_, text) in [
        ("facade-1.0.0", "pub use shared::Thing; use hidden::Other;"),
        ("direct-1.0.0", "use hidden::Other;"),
        ("shared-2.0.0", "pub use deeper::*;"),
        ("hidden-1.0.0", "pub use beyond::*;"),
        ("deeper-1.0.0", ""),
        ("beyond-1.0.0", ""),
    ] {
        let sources = format!("{home}/registry/src/index/{crate_}/src");
        fs::create_dir_all(&sources).unwrap();
        fs::write(format!("{sources}/lib.rs"), text).unwrap();
    }
    let outside = |id: &str| registry(home, id);
    let project = project_in(
        home,
        vec![metadata(
            vec![
                local("app 0.1.0"),
                outside("facade 1.0.0"),
                outside("direct 1.0.0"),
                outside("shared 2.0.0"),
                outside("hidden 1.0.0"),
                outside("deeper 1.0.0"),
                outside("beyond 1.0.0"),
            ],
            Some(vec![
                node(
                    "app 0.1.0",
                    &[
                        ("facade", "facade 1.0.0", None),
                        ("direct", "direct 1.0.0", None),
                    ],
                ),
                node(
                    "facade 1.0.0",
                    &[
                        ("shared", "shared 2.0.0", None),
                        ("hidden", "hidden 1.0.0", None),
                    ],
                ),
                node(
                    "direct 1.0.0",
                    &[
                        ("shared", "shared 2.0.0", None),
                        ("hidden", "hidden 1.0.0", None),
                    ],
                ),
                node("shared 2.0.0", &[("deeper", "deeper 1.0.0", None)]),
                node("hidden 1.0.0", &[("beyond", "beyond 1.0.0", None)]),
                node("deeper 1.0.0", &[]),
                node("beyond 1.0.0", &[]),
            ]),
        )],
    );

    // Both ways to `shared` lead to the one crate, and `hidden` is not there.
    assert_eq!(
        crates(&project),
        ["app", "deeper", "direct", "facade", "shared"]
    );
    assert_eq!(links(&project, "facade"), pairs(&[("shared", "shared")]));
    assert_eq!(links(&project, "direct"), pairs(&[("shared", "shared")]));
    assert_eq!(find(&project, "app")["is_workspace_member"], true);
    assert_eq!(find(&project, "shared")["is_workspace_member"], false);
    let folder = PathBuf::from(format!("{home}/registry/src/index/shared-2.0.0"));
    assert!(
        project
            .outside
            .contains(&(folder, "shared 2.0.0/".to_owned()))
    );
}

#[test]
fn a_renamed_dependency_is_linked_by_the_name_it_is_used_by() {
    let project = project_in(
        HOME,
        vec![metadata(
            vec![local("app 0.1.0"), registry(HOME, "serde-json 1.0.0")],
            Some(vec![
                node("app 0.1.0", &[("json", "serde-json 1.0.0", None)]),
                node("serde-json 1.0.0", &[]),
            ]),
        )],
    );

    assert_eq!(links(&project, "app"), pairs(&[("json", "serde_json")]));
}

#[test]
fn a_library_whose_tests_use_a_crate_that_uses_it_makes_no_circle() {
    let mut core = local("core 0.1.0");
    core["targets"].as_array_mut().unwrap().push(target(
        "test",
        "whole",
        "/tree/core/tests/whole.rs",
    ));
    let project = project_in(
        HOME,
        vec![metadata(
            vec![core, local("support 0.1.0"), local("other 0.1.0")],
            Some(vec![
                node(
                    "core 0.1.0",
                    &[
                        ("support", "support 0.1.0", Some("dev")),
                        ("other", "other 0.1.0", Some("dev")),
                    ],
                ),
                node("support 0.1.0", &[("core", "core 0.1.0", None)]),
                node("other 0.1.0", &[("core", "core 0.1.0", Some("dev"))]),
            ]),
        )],
    );

    assert_eq!(links(&project, "support"), pairs(&[("core", "core")]));
    // Either of two links that only tests need may stay, but not both.
    assert_eq!(links(&project, "core"), pairs(&[("other", "other")]));
    assert_eq!(links(&project, "other"), []);
    assert_eq!(
        links(&project, "whole"),
        pairs(&[("core", "core"), ("other", "other"), ("support", "support")])
    );
}

#[test]
fn a_macro_crate_is_named_as_one_and_a_build_script_has_its_own_dependencies() {
    let mut app = local("app 0.1.0");
    app["targets"].as_array_mut().unwrap().push(target(
        "custom-build",
        "build-script-build",
        "/tree/app/build.rs",
    ));
    let mut derive = local("derive 0.1.0");
    derive["targets"][0]["kind"] = json!(["proc-macro"]);
    let project = project_in(
        HOME,
        vec![metadata(
            vec![app, derive, local("generate 0.1.0")],
            Some(vec![
                node(
                    "app 0.1.0",
                    &[
                        ("derive", "derive 0.1.0", None),
                        ("generate", "generate 0.1.0", Some("build")),
                    ],
                ),
                node("derive 0.1.0", &[]),
                node("generate 0.1.0", &[]),
            ]),
        )],
    );

    assert_eq!(find(&project, "derive")["is_proc_macro"], true);
    assert_eq!(find(&project, "app")["is_proc_macro"], false);
    assert_eq!(links(&project, "app"), pairs(&[("derive", "derive")]));
    assert_eq!(
        links(&project, "build_script_build"),
        pairs(&[("generate", "generate")])
    );
}

#[test]
fn a_package_that_two_workspaces_use_is_one_crate() {
    let mut first = node("shared 0.1.0", &[]);
    first["features"] = json!(["one"]);
    let mut second = node("shared 0.1.0", &[]);
    second["features"] = json!(["two"]);
    let project = project_in(
        HOME,
        vec![
            metadata(
                vec![local("app 0.1.0"), local("shared 0.1.0")],
                Some(vec![
                    node("app 0.1.0", &[("shared", "shared 0.1.0", None)]),
                    first,
                ]),
            ),
            metadata(
                vec![local("tool 0.1.0"), local("shared 0.1.0")],
                Some(vec![
                    node("tool 0.1.0", &[("shared", "shared 0.1.0", None)]),
                    second,
                ]),
            ),
        ],
    );

    assert_eq!(crates(&project), ["app", "shared", "tool"]);
    assert_eq!(links(&project, "app"), links(&project, "tool"));
    assert_eq!(
        find(&project, "shared")["cfg"],
        json!(["unix", "test", "feature=\"one\"", "feature=\"two\""])
    );
}

#[test]
fn without_dependencies_the_packages_of_the_tree_are_still_linked() {
    let mut app = local("app 0.1.0");
    app["dependencies"] = json!([
        { "name": "my-lib", "rename": "own", "kind": null, "path": "/tree/my-lib",
          "features": ["fast"], "optional": false, "uses_default_features": true },
        { "name": "serde", "rename": null, "kind": null, "features": [] },
        { "name": "support", "rename": null, "kind": "dev", "path": "/tree/support",
          "features": [] },
    ]);
    let mut library = local("my-lib 0.1.0");
    library["features"] = json!({
        "default": ["std"], "std": [], "fast": ["simd"], "simd": [], "rare": []
    });
    let project = project_in(
        HOME,
        vec![metadata(vec![app, library, local("support 0.1.0")], None)],
    );

    assert_eq!(
        links(&project, "app"),
        pairs(&[("own", "my_lib"), ("support", "support")])
    );
    assert_eq!(
        find(&project, "my_lib")["cfg"],
        json!([
            "unix",
            "test",
            "feature=\"default\"",
            "feature=\"fast\"",
            "feature=\"simd\"",
            "feature=\"std\""
        ])
    );
}

#[test]
fn a_manifest_that_leads_out_of_the_tree_is_not_followed() {
    let mut app = local("app 0.1.0");
    app["targets"] = json!([
        target("lib", "app", "/tree/app/../shared/lib.rs"),
        target("bin", "secret", "/tree/app/../../home/reviewer/.netrc"),
    ]);
    app["targets"][0]["edition"] = json!("3000");
    let outside = package(
        "private 0.1.0",
        "/home/reviewer/private/Cargo.toml",
        json!({}),
    );
    let disguised = package(
        "disguised 0.1.0",
        "/tree/../home/reviewer/private/Cargo.toml",
        json!({}),
    );
    let mut greedy = registry(HOME, "greedy 1.0.0");
    greedy["targets"][0]["src_path"] = json!("/cargo/credentials.toml");
    let mut quoted = node(
        "app 0.1.0",
        &[
            ("private", "private 0.1.0", None),
            ("disguised", "disguised 0.1.0", None),
            ("greedy", "greedy 1.0.0", None),
        ],
    );
    quoted["features"] = json!(["a\"b", "plain"]);
    let project = project_in(
        HOME,
        vec![metadata(
            vec![app, outside, disguised, greedy],
            Some(vec![quoted]),
        )],
    );

    assert_eq!(crates(&project), ["app"]);
    let app = find(&project, "app");
    let shared = files::plain(Path::new("/tree/shared"));
    assert_eq!(app["root_module"], json!(shared.join("lib.rs")));
    assert_eq!(
        app["source"]["include_dirs"],
        json!([files::plain(Path::new("/tree/app")), shared])
    );
    assert_eq!(app["edition"], "2024");
    assert_eq!(app["cfg"], json!(["unix", "test", "feature=\"plain\""]));
}
