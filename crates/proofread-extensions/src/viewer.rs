//! File viewers: what a plugin shows of a changed file beside its text.
//!
//! A viewer's function runs in a script engine of its own, on whichever thread
//! asks. It shares nothing with the plugin's view: it is given the two sides,
//! and there is nothing else it can reach.

use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_shell::{HostArguments, HostError, HostResult, HostValue};
use proofread_generated::PathPattern;
use proofread_viewer::{MAX_VIEWER_SIDE_BYTES, ViewerAnswer};
use rquickjs::{CatchResultExt as _, Context, Ctx, Function, Module, Object, Runtime, TypedArray};

use crate::bridge::BridgeState;

pub const VIEWER_HOST_FUNCTION: &str = "register_file_viewer";

const MAX_VIEWERS: usize = 8;
const MAX_VIEWER_ID: usize = 64;
const MAX_VIEWER_TITLE: usize = 40;
const MAX_PATTERNS: usize = 32;
const MAX_MODULE_BYTES: u64 = 1024 * 1024;

/// How long a viewer may work on one file.
const VIEWER_TIMEOUT: Duration = Duration::from_secs(10);

const VIEWER_MEMORY: usize = 256 * 1024 * 1024;

/// Well within the stack of the threads it runs on.
const VIEWER_STACK: usize = 512 * 1024;

#[derive(Clone, Debug)]
pub struct FileViewer {
    id: String,
    title: String,
    plugin: String,
    session: u64,
    files: Arc<[PathPattern]>,
    module: Arc<str>,
    source: Arc<str>,
}

/// The same viewer of the same load.
impl PartialEq for FileViewer {
    fn eq(&self, other: &Self) -> bool {
        (self.session, &self.id) == (other.session, &other.id)
    }
}

impl FileViewer {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    pub fn shows(&self, path: &str) -> bool {
        self.files.iter().any(|pattern| pattern.matches(path))
    }

    /// Works until the plugin's function answers, fails, takes too long or is
    /// `stopped`: not for the thread that draws. A side that is not there is
    /// `None`. The error is a sentence.
    pub fn compare(
        &self,
        path: &str,
        original: Option<&[u8]>,
        modified: Option<&[u8]>,
        stopped: &Arc<AtomicBool>,
    ) -> Result<ViewerAnswer, String> {
        for side in [original, modified].into_iter().flatten() {
            if side.len() > MAX_VIEWER_SIDE_BYTES {
                return Err(format!(
                    "It is {}; a viewer is given files up to {}.",
                    proofread_viewer::size_words(side.len() as u64),
                    proofread_viewer::size_words(MAX_VIEWER_SIDE_BYTES as u64)
                ));
            }
        }
        let json = self.answer(path, original, modified, stopped, VIEWER_TIMEOUT)?;
        ViewerAnswer::from_json(&json)
            .map_err(|problem| format!("The viewer's answer cannot be used: {problem}."))
    }

    fn answer(
        &self,
        path: &str,
        original: Option<&[u8]>,
        modified: Option<&[u8]>,
        stopped: &Arc<AtomicBool>,
        timeout: Duration,
    ) -> Result<String, String> {
        let unavailable = |error: rquickjs::Error| format!("The viewer could not start: {error}.");
        let runtime = Runtime::new().map_err(unavailable)?;
        runtime.set_memory_limit(VIEWER_MEMORY);
        runtime.set_max_stack_size(VIEWER_STACK);
        let ends = Instant::now() + timeout;
        let is_late = Arc::new(AtomicBool::new(false));
        runtime.set_interrupt_handler(Some(Box::new({
            let (stopped, is_late) = (Arc::clone(stopped), Arc::clone(&is_late));
            move || {
                if Instant::now() >= ends {
                    is_late.store(true, Ordering::Relaxed);
                }
                is_late.load(Ordering::Relaxed) || stopped.load(Ordering::Relaxed)
            }
        })));
        let context = Context::full(&runtime).map_err(unavailable)?;
        context
            .with(|ctx| {
                call(&ctx, &self.module, &self.source, path, original, modified)
                    .catch(&ctx)
                    .map_err(|error| match error {
                        rquickjs::CaughtError::Exception(thrown) => {
                            thrown.message().unwrap_or_else(|| thrown.to_string())
                        }
                        other => other.to_string(),
                    })
            })
            .map_err(|message| {
                if is_late.load(Ordering::Relaxed) {
                    return format!("The viewer took longer than {} s.", timeout.as_secs_f32());
                }
                let message = message.trim().trim_end_matches('.');
                format!("The viewer failed: {message}.")
            })
    }
}

fn call<'js>(
    ctx: &Ctx<'js>,
    module: &str,
    source: &str,
    path: &str,
    original: Option<&[u8]>,
    modified: Option<&[u8]>,
) -> rquickjs::Result<String> {
    let throw = |message: &str| rquickjs::Exception::throw_type(ctx, message);
    let (module, evaluated) = Module::declare(ctx.clone(), module, source)?.eval()?;
    evaluated.finish::<()>()?;
    let compare: Function = module
        .get("default")
        .map_err(|_| throw("its module has no function as its default export"))?;
    let input = Object::new(ctx.clone())?;
    input.set("path", path)?;
    input.set("original", side(ctx, original)?)?;
    input.set("modified", side(ctx, modified)?)?;
    let answer: rquickjs::promise::MaybePromise = compare.call((input,))?;
    let answer: rquickjs::Value = answer.finish()?;
    match ctx.json_stringify(answer)? {
        Some(json) => json.to_string(),
        None => Err(throw("it answered nothing")),
    }
}

/// `{ text }`, or `{ bytes }` when it is not text; `null` when it is not there.
fn side<'js>(ctx: &Ctx<'js>, bytes: Option<&[u8]>) -> rquickjs::Result<rquickjs::Value<'js>> {
    let Some(bytes) = bytes else {
        return Ok(rquickjs::Value::new_null(ctx.clone()));
    };
    let side = Object::new(ctx.clone())?;
    match std::str::from_utf8(bytes) {
        Ok(text) => side.set("text", text)?,
        Err(_) => side.set("bytes", TypedArray::<u8>::new(ctx.clone(), bytes)?)?,
    }
    Ok(side.into_value())
}

#[derive(Default)]
pub(crate) struct ViewerFamily {
    viewers: Vec<FileViewer>,
    /// The folder of the plugin that is loading.
    root: PathBuf,
}

impl ViewerFamily {
    pub(crate) fn begin_load(&mut self, root: &Path) {
        self.root = root.to_owned();
    }

    pub(crate) fn unload(&mut self, plugin: &str) {
        self.viewers.retain(|viewer| viewer.plugin != plugin);
    }

    pub(crate) fn viewers(&self) -> &[FileViewer] {
        &self.viewers
    }

    pub(crate) fn register(
        &mut self,
        plugin: &str,
        session: u64,
        id: &str,
        title: &str,
        options: &ViewerOptions,
    ) -> Result<u64, String> {
        let is_id = !id.is_empty()
            && id.len() <= MAX_VIEWER_ID
            && id
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-');
        if !is_id {
            return Err(format!(
                "a file viewer's id must be at most {MAX_VIEWER_ID} lowercase letters, digits or \
                 `-`; got {id:?}"
            ));
        }
        let title = title.trim();
        if title.is_empty()
            || title.chars().count() > MAX_VIEWER_TITLE
            || title.chars().any(char::is_control)
        {
            return Err(format!(
                "a file viewer needs a title of at most {MAX_VIEWER_TITLE} characters"
            ));
        }
        let own = self.viewers.iter().filter(|viewer| viewer.plugin == plugin);
        if own.clone().any(|viewer| viewer.id == id) {
            return Err(format!("file viewer `{id}` is already declared"));
        }
        if own.count() >= MAX_VIEWERS {
            return Err(format!(
                "a plugin may declare at most {MAX_VIEWERS} file viewers"
            ));
        }
        if options.files.is_empty() || options.files.len() > MAX_PATTERNS {
            return Err(format!(
                "`files` must name 1 to {MAX_PATTERNS} files or patterns"
            ));
        }
        let files = options
            .files
            .iter()
            .map(|line| PathPattern::parse(line).map_err(|why| format!("`files`: {line:?} {why}")))
            .collect::<Result<_, _>>()?;
        self.viewers.push(FileViewer {
            id: id.to_owned(),
            title: title.to_owned(),
            plugin: plugin.to_owned(),
            session,
            files,
            module: options.module.as_str().into(),
            source: read_module(&self.root, &options.module)?.into(),
        });
        Ok(session)
    }
}

/// Read while the plugin loads, so that what runs is what was approved.
fn read_module(root: &Path, module: &str) -> Result<String, String> {
    let is_within = Path::new(module)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if module.is_empty() || !is_within {
        return Err(format!(
            "`module` must be a file in the plugin's folder; got {module:?}"
        ));
    }
    let failed = |error: std::io::Error| format!("`module` {module:?} cannot be read: {error}");
    let root = root.canonicalize().map_err(failed)?;
    let path = root.join(module).canonicalize().map_err(failed)?;
    if !path.starts_with(&root) {
        return Err(format!(
            "`module` {module:?} leads out of the plugin's folder"
        ));
    }
    let found = path.metadata().map_err(failed)?;
    if !found.is_file() || found.len() > MAX_MODULE_BYTES {
        return Err(format!(
            "`module` {module:?} must be a file of at most {} KiB",
            MAX_MODULE_BYTES / 1024
        ));
    }
    std::fs::read_to_string(&path).map_err(failed)
}

#[derive(Debug, Default)]
pub(crate) struct ViewerOptions {
    files: Vec<String>,
    module: String,
}

impl ViewerOptions {
    fn from_host_value(value: Option<&HostValue>) -> Result<Self, String> {
        let Some(fields) = value.and_then(HostValue::as_object) else {
            return Err("a file viewer needs the options `files` and `module`".to_owned());
        };
        let mut options = Self::default();
        for (name, value) in fields {
            match name.as_str() {
                "files" => {
                    options.files = value
                        .as_array()
                        .and_then(|files| {
                            files
                                .iter()
                                .map(|file| file.as_str().map(str::to_owned))
                                .collect()
                        })
                        .ok_or("`files` must be an array of strings")?;
                }
                "module" => {
                    options.module = value
                        .as_str()
                        .ok_or("`module` must be a string")?
                        .to_owned();
                }
                other => return Err(format!("unknown file viewer option `{other}`")),
            }
        }
        Ok(options)
    }
}

pub(crate) fn register_viewer(
    bridge: &Rc<RefCell<BridgeState>>,
    arguments: &HostArguments,
) -> HostResult {
    let id = arguments.string(0)?;
    let title = arguments.string(1)?;
    let options = ViewerOptions::from_host_value(arguments.get(2)).map_err(HostError::new)?;
    let session = bridge
        .borrow_mut()
        .register_file_viewer(id, title, &options)
        .map_err(HostError::new)?;
    Ok(HostValue::from(session))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewer(source: &str) -> FileViewer {
        FileViewer {
            id: "test".to_owned(),
            title: "Test".to_owned(),
            plugin: "dev.test".to_owned(),
            session: 1,
            files: Arc::from([PathPattern::parse("*.lock").expect("a pattern")]),
            module: "viewer.js".into(),
            source: source.into(),
        }
    }

    fn compare(source: &str, original: Option<&[u8]>, modified: Option<&[u8]>) -> Outcome {
        viewer(source).compare("a.lock", original, modified, &Arc::default())
    }

    type Outcome = Result<ViewerAnswer, String>;

    #[test]
    fn a_viewer_is_given_both_sides_and_its_answer_is_read() {
        let source = r#"
            const say = (side) => side === null ? "none"
                : side.text !== undefined ? `text ${side.text}` : `bytes ${[...side.bytes]}`;
            export default ({ path, original, modified }) =>
                ({ summary: `${path}: ${say(original)}, ${say(modified)}` });
        "#;
        let summary = |original, modified| {
            compare(source, original, modified)
                .expect("an answer")
                .summary
        };
        assert_eq!(
            summary(Some(b"hi"), Some(&[0xff, 0])),
            "a.lock: text hi, bytes 255,0"
        );
        assert_eq!(summary(None, Some(b"")), "a.lock: none, text");
    }

    #[test]
    fn a_viewer_may_answer_later() {
        let source = "export default async () => ({ summary: await 'done' });";
        assert_eq!(compare(source, None, None).unwrap().summary, "done");
    }

    #[test]
    fn a_viewer_that_fails_says_why_in_a_sentence() {
        for (source, wanted) in [
            (
                "export default () => { throw new Error('no such section') }",
                "The viewer failed: no such section.",
            ),
            (
                "export const other = 1",
                "The viewer failed: its module has no function as its default export.",
            ),
            (
                "export default () => undefined",
                "The viewer failed: it answered nothing.",
            ),
            (
                "export default () => ({ summary: '' })",
                "The viewer's answer cannot be used: `summary` must not be empty.",
            ),
        ] {
            assert_eq!(compare(source, None, None).unwrap_err(), wanted, "{source}");
        }
        let broken = compare("export default (", None, None).unwrap_err();
        assert!(broken.starts_with("The viewer failed: "), "{broken}");
    }

    #[test]
    fn a_viewer_reaches_nothing_but_what_it_is_given() {
        let imports = compare(
            "import { claim_settings } from 'proofread'; export default () => ({ summary: 'x' })",
            None,
            None,
        );
        assert!(imports.is_err(), "there is no host to import");
        let source = "export default () => ({ summary: ['fetch', 'require', 'process', 'console', \
                      'std', 'os'].filter((name) => name in globalThis).join() || 'nothing' })";
        assert_eq!(compare(source, None, None).unwrap().summary, "nothing");
    }

    #[test]
    fn a_viewer_that_does_not_end_is_stopped() {
        let endless = viewer("export default () => { for (;;) {} }");
        let answer = |stopped: bool, timeout| {
            let stopped = Arc::new(AtomicBool::new(stopped));
            endless.answer("a.lock", None, None, &stopped, timeout)
        };
        assert_eq!(
            answer(false, Duration::from_millis(50)).unwrap_err(),
            "The viewer took longer than 0.05 s."
        );
        let began = Instant::now();
        assert!(answer(true, Duration::from_secs(60)).is_err());
        assert!(began.elapsed() < Duration::from_secs(10), "it was stopped");
    }

    #[test]
    fn a_viewer_cannot_take_all_memory_or_the_whole_stack() {
        let hoards = "export default () => { const all = []; for (;;) all.push('x'.repeat(1e6) + all.length) }";
        assert!(compare(hoards, None, None).is_err());
        let deep = "const down = () => down() + 1; export default () => ({ summary: `${down()}` })";
        assert!(compare(deep, None, None).is_err());
    }

    #[test]
    fn a_side_too_large_is_not_handed_over() {
        let large = vec![b'a'; MAX_VIEWER_SIDE_BYTES + 1];
        let refused = compare(
            "export default () => ({ summary: 'x' })",
            Some(&large),
            None,
        );
        assert!(refused.unwrap_err().contains("up to 4.2 MB"));
    }

    fn packages(path: &str, original: &str, modified: &str) -> (String, Vec<String>) {
        let source = include_str!("../../../plugins/lockfiles/viewer.js");
        let (original, modified) = (original.as_bytes(), modified.as_bytes());
        let answer = viewer(source)
            .compare(path, Some(original), Some(modified), &Arc::default())
            .expect("the lockfile viewer answers");
        let rows = answer.parts.iter().flat_map(|part| match part {
            proofread_viewer::Part::Table { rows, .. } => rows.as_slice(),
            _ => &[],
        });
        let rows = rows
            .map(|row| {
                let note = row.note.as_ref().map(|note| format!(" [{note}]"));
                format!("{}{}", row.cells.join(" | "), note.unwrap_or_default())
            })
            .collect();
        (answer.summary, rows)
    }

    #[test]
    fn the_lockfile_viewer_says_what_changed_in_a_cargo_lock() {
        let package = |name: &str, version: &str, source: &str| {
            format!(
                "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\
                 source = \"{source}\"\ndependencies = [\n \"version\",\n]\n\n"
            )
        };
        let registry = "registry+https://github.com/rust-lang/crates.io-index";
        let before = [
            package("anyhow", "1.0.1", registry),
            package("gone", "0.1.0", registry),
            package("moved", "1.0.0", registry),
            package("same", "2.0.0", registry),
            package("syn", "2.0.0", registry),
            package("wgpu", "0.19.0", registry),
        ];
        let after = [
            package("anyhow", "1.0.10", registry),
            package("moved", "1.0.0", "git+https://example.com/moved#abc"),
            package("new", "0.1.0", registry),
            package("same", "2.0.0", registry),
            package("syn", "2.0.0", registry),
            package("syn", "3.0.0", registry),
            package("wgpu", "0.20.0", registry),
        ];
        let (summary, rows) = packages("x/Cargo.lock", &before.concat(), &after.concat());
        assert_eq!(
            summary,
            "2 upgraded, 1 changed, 2 added, 1 removed, 1 breaking"
        );
        assert_eq!(
            rows,
            [
                "moved | 1.0.0 | 1.0.0 [new source]",
                "wgpu | 0.19.0 | 0.20.0 [breaking version]",
                "syn |  | 3.0.0 [now in 2 versions]",
                "anyhow | 1.0.1 | 1.0.10",
                "gone | 0.1.0 | ",
                "new |  | 0.1.0",
            ],
            "what needs a look comes first"
        );
    }

    #[test]
    fn the_lockfile_viewer_reads_the_other_formats() {
        let uv = |version: &str| {
            format!(
                "version = 1\n\n[[package]]\nname = \"ruff\"\nversion = \"{version}\"\n\
                 source = {{ registry = \"https://pypi.org/simple\" }}\n\n[package.metadata]\n\
                 version = \"9\"\n"
            )
        };
        let pnpm = |version: &str| {
            format!(
                "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies: {{}}\n\n\
                 packages:\n\n  '@types/node@{version}':\n    resolution: {{integrity: x}}\n\n  \
                 left-pad@1.0.0:\n    resolution: {{integrity: y}}\n\nsnapshots:\n\n  \
                 other@{version}: {{}}\n"
            )
        };
        let npm = |version: &str| {
            format!(
                r#"{{"packages": {{"": {{"version": "1.0.0"}},
                    "node_modules/a/node_modules/@b/c": {{"version": "{version}",
                    "resolved": "https://registry.npmjs.org/c-{version}.tgz"}}}}}}"#
            )
        };
        let flake = |rev: &str, at: u64| {
            format!(
                r#"{{"nodes": {{"nixpkgs": {{"locked": {{"lastModified": {at}, "owner": "NixOS",
                    "repo": "nixpkgs", "rev": "{rev}", "type": "github"}}}},
                    "root": {{"inputs": {{"nixpkgs": "nixpkgs"}}}}}}, "root": "root"}}"#
            )
        };
        let (old, new) = ("a".repeat(40), "b".repeat(40));
        for (path, before, after, wanted) in [
            ("uv.lock", uv("0.4.0"), uv("0.4.1"), "ruff | 0.4.0 | 0.4.1"),
            (
                "pnpm-lock.yaml",
                pnpm("20.1.0"),
                pnpm("22.0.0"),
                "@types/node | 20.1.0 | 22.0.0 [breaking version]",
            ),
            (
                "package-lock.json",
                npm("1.2.0"),
                npm("1.1.0"),
                "@b/c | 1.2.0 | 1.1.0 [downgrade]",
            ),
            (
                "flake.lock",
                flake(&old, 1_700_000_000),
                flake(&new, 1_710_000_000),
                "nixpkgs | aaaaaaaa (2023-11-14) | bbbbbbbb (2024-03-09)",
            ),
        ] {
            let (_, rows) = packages(path, &before, &after);
            assert_eq!(rows, [wanted], "{path}");
        }
        let same = uv("0.4.0");
        let (summary, rows) = packages("uv.lock", &same, &format!("{same}\n# touched"));
        assert_eq!((summary.as_str(), rows.len()), ("No package changed", 0));
    }

    #[test]
    fn the_lockfile_viewer_reads_a_lockfile_of_this_size_in_time() {
        let lock = include_str!("../../../Cargo.lock");
        let began = Instant::now();
        let (summary, rows) = packages("Cargo.lock", "", lock);
        assert!(summary.ends_with(" added"), "{summary}");
        assert_eq!(rows.len(), 400, "the rest is counted");
        assert!(
            began.elapsed() < VIEWER_TIMEOUT / 2,
            "{:?}",
            began.elapsed()
        );
    }

    fn register(root: &Path, id: &str, files: &[&str], module: &str) -> Result<u64, String> {
        let mut family = ViewerFamily::default();
        family.begin_load(root);
        let options = ViewerOptions {
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            module: module.to_owned(),
        };
        family.register("dev.test", 7, id, "Test", &options)
    }

    #[test]
    fn a_viewer_is_declared_with_its_files_and_a_module_of_its_own_folder() {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path().join("plugin");
        std::fs::create_dir(&root).expect("the plugin's folder");
        std::fs::write(root.join("viewer.js"), "export default 1").expect("a module");
        std::fs::write(folder.path().join("outside.js"), "").expect("a file outside");
        assert_eq!(register(&root, "locks", &["*.lock"], "viewer.js"), Ok(7));
        for (id, files, module, wanted) in [
            ("Locks", &["*.lock"][..], "viewer.js", "id must be"),
            ("locks", &[], "viewer.js", "`files` must name"),
            ("locks", &["a//b"], "viewer.js", "two / in a row"),
            ("locks", &["*.lock"], "", "in the plugin's folder"),
            (
                "locks",
                &["*.lock"],
                "../outside.js",
                "in the plugin's folder",
            ),
            ("locks", &["*.lock"], "missing.js", "cannot be read"),
        ] {
            let refusal = register(&root, id, files, module).expect_err(wanted);
            assert!(
                refusal.contains(wanted),
                "{refusal:?} should say {wanted:?}"
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(folder.path().join("outside.js"), root.join("link.js"))
                .expect("a link");
            let refusal = register(&root, "locks", &["*.lock"], "link.js").unwrap_err();
            assert!(refusal.contains("leads out of"), "{refusal}");
        }
    }
}
