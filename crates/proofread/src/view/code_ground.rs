//! Where the code of one side of the review is: which repository holds it, and
//! under which tree.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use proofread_comparison::{ChangedFile, FileSide, Side};
use proofread_git::{tree_in, tree_of};
use proofread_language::Isolation;

use super::editor::is_under;
use super::*;
use crate::code::CodeService;
use crate::host::RepositoryHost;

const NO_TREE: &str = "Start a review of these changes to look up names in them.";

/// As many as a question may name.
const MOST_FIRST: usize = 5000;

const SAMPLE: &str = "The sample review has no code to look names up in.";

/// One side of the review, as a revision of a repository.
#[derive(Clone)]
pub(super) struct Ground {
    /// What tells the repository from every other, and what it is called.
    pub(super) repository: String,
    pub(super) name: String,
    /// The short id of its commit. Uncommitted changes have none.
    pub(super) revision: Option<String>,
    /// The checkout whose environment has the project's tools.
    pub(super) checkout: Option<PathBuf>,
    pub(super) isolation: Isolation,
    files: Files,
}

#[derive(Clone)]
enum Files {
    Held(Held),
    /// A commit of a pull request, which the open repository may have.
    Pulled {
        commit: String,
        open: Option<PathBuf>,
        store: PathBuf,
        address: String,
    },
}

/// A tree that is in a repository on some computer.
#[derive(Clone)]
pub(super) struct Held {
    pub(super) host: RepositoryHost,
    pub(super) path: PathBuf,
    pub(super) tree: String,
}

impl Ground {
    /// Whether it is known at once that the code is there.
    pub(super) fn is_held(&self) -> bool {
        matches!(self.files, Files::Held(_))
    }

    /// The computer that the servers which answer about it are on.
    pub(super) fn host(&self) -> RepositoryHost {
        match &self.files {
            Files::Held(held) => held.host.clone(),
            Files::Pulled { .. } => RepositoryHost::Local,
        }
    }

    /// `None` when it has to be fetched. Reads from the disk.
    pub(super) fn look(&self) -> Result<Option<Held>, String> {
        match &self.files {
            Files::Held(held) => Ok(Some(held.clone())),
            Files::Pulled { open: None, .. } => Ok(None),
            Files::Pulled {
                open: Some(open),
                commit,
                ..
            } => held_in(open, commit),
        }
    }

    /// Waits for the network, unless the commit was fetched before.
    pub(super) fn fetch(
        &self,
        service: &CodeService,
        stopped: &AtomicBool,
    ) -> Result<Held, String> {
        match &self.files {
            Files::Held(held) => Ok(held.clone()),
            Files::Pulled {
                commit,
                store,
                address,
                ..
            } => {
                service.fetch(store, address, commit, stopped)?;
                held_in(store, commit)?
                    .ok_or_else(|| format!("{commit} is not there after it was fetched."))
            }
        }
    }

    /// What a reviewer is asked to allow. An answer holds for the
    /// [`Self::repository`], whatever is asked about in it later.
    pub(super) fn asking_words(&self, server: &str) -> String {
        let (reading, covered) = match &self.files {
            Files::Held(held) => {
                let host = held.host.alias().map(|alias| alias.as_str());
                let place = host.unwrap_or("this computer");
                let covered = match host {
                    // A pull request is read on this computer, and asked about.
                    Some(_) => "every review of this repository there",
                    None => {
                        "your own reviews of this repository, and pull requests, which are \
                         downloaded when needed and only read in a sandbox"
                    }
                };
                let reading = format!(
                    "{server} reads a copy of this code on {place}, in a sandbox where there is \
                     one. If the project has a direnv environment, it is loaded first, outside \
                     the sandbox"
                );
                (reading, covered)
            }
            Files::Pulled { open, .. } => {
                let covered = match open {
                    Some(_) => {
                        "all pull requests to this repository, and your own reviews of it. For \
                         those the project's direnv environment is loaded outside the sandbox, \
                         and the code is read without one where there is none"
                    }
                    None => "all pull requests to this repository",
                };
                let reading = format!(
                    "Proofread downloads this code if it is not here yet, and {server} reads a \
                     copy of it on this computer, in a sandbox"
                );
                (reading, covered)
            }
        };
        format!(
            "To answer, {reading}. Allowing it covers {covered}. You can take this back in \
             Settings."
        )
    }

    /// As in "the files of".
    pub(super) fn of_words(&self) -> &str {
        self.revision
            .as_deref()
            .unwrap_or("the uncommitted changes")
    }

    /// After a path.
    pub(super) fn at_words(&self) -> String {
        match &self.revision {
            Some(revision) => format!("at {revision}"),
            None => "with the uncommitted changes".to_owned(),
        }
    }
}

fn held_in(path: &std::path::Path, commit: &str) -> Result<Option<Held>, String> {
    let tree = tree_of(path, commit).map_err(|problem| problem.message().to_owned())?;
    Ok(tree.map(|tree| Held {
        host: RepositoryHost::Local,
        path: path.to_path_buf(),
        tree,
    }))
}

pub(super) fn side_of(file: &ChangedFile, side: Side) -> &FileSide {
    match side {
        Side::Original => file.original(),
        Side::Modified => file.modified(),
    }
}

impl Proofread {
    /// Why no name on screen can be looked up, whatever file it is in.
    pub(super) fn code_unavailable(&self, cx: &App) -> Option<String> {
        match self.active {
            Some(ActiveSource::Sample) => Some(SAMPLE.to_owned()),
            Some(ActiveSource::Local) => {
                // The original side of staged changes has one, but the lines
                // that are read are on the other.
                let shown = self.detail.read(cx).comparison()?.modified();
                tree_in(shown.id()).is_none().then(|| NO_TREE.to_owned())
            }
            _ => None,
        }
    }

    /// The code of this side, or why it cannot be had, in a sentence.
    pub(super) fn ground(
        &self,
        side: Side,
        service: &CodeService,
        cx: &App,
    ) -> Result<Ground, String> {
        if let Some(why) = self.code_unavailable(cx) {
            return Err(why);
        }
        let comparison = self.detail.read(cx).comparison();
        let comparison = comparison.ok_or("Choose a commit or open a review first.")?;
        let snapshot = match side {
            Side::Original => comparison.original(),
            Side::Modified => comparison.modified(),
        };
        if matches!(self.active, Some(ActiveSource::Forge { .. })) {
            return self.pulled_ground(snapshot.id().as_str(), service, cx);
        }
        let tree = tree_in(snapshot.id()).ok_or(NO_TREE)?.to_owned();
        let local = self.local.read(cx);
        let summary = local.summary().ok_or("Open a repository first.")?;
        Ok(Ground {
            repository: summary.id().as_str().to_owned(),
            name: summary.repository_name(),
            revision: short_id_in(snapshot.label()),
            checkout: summary.workdir().map(PathBuf::from),
            isolation: Isolation::Preferred,
            files: Files::Held(Held {
                host: local.host().clone(),
                path: summary.path().to_path_buf(),
                tree,
            }),
        })
    }

    /// Somebody else wrote this code, so it is only read in a sandbox.
    fn pulled_ground(
        &self,
        snapshot: &str,
        service: &CodeService,
        cx: &App,
    ) -> Result<Ground, String> {
        let commit = snapshot.rsplit('/').next().filter(|id| is_commit(id));
        let commit = commit.ok_or("This review does not say which commits its files are from.")?;
        let opened = self.extensions.read(cx).forge_opened_address();
        let address = opened
            .and_then(|(_, page)| repository_of(&page))
            .ok_or("This review does not say which repository its files are in.")?;
        let local = self.local.read(cx);
        // The objects of a repository on another computer are on that one.
        let open = local.summary().filter(|_| {
            !local.host().is_remote() && self.check_repository_of_pull_request(cx).is_ok()
        });
        let remote = open.and_then(|_| self.remote_at(&address, cx));
        Ok(Ground {
            repository: match open {
                Some(open) => open.id().as_str().to_owned(),
                None => address.to_ascii_lowercase(),
            },
            name: match open {
                Some(open) => open.repository_name(),
                None => place_in(&address).to_owned(),
            },
            revision: Some(commit.chars().take(7).collect()),
            checkout: open.and_then(|open| open.workdir().map(PathBuf::from)),
            isolation: Isolation::Required,
            files: Files::Pulled {
                commit: commit.to_owned(),
                open: open.map(|open| open.path().to_path_buf()),
                store: service.store_of(&address),
                address: remote.unwrap_or_else(|| format!("{address}.git")),
            },
        })
    }

    /// How the open repository reaches the one at this web address, so that a
    /// private one is reached as the reviewer reaches it.
    fn remote_at(&self, address: &str, cx: &App) -> Option<String> {
        let page = format!("{address}/");
        let remotes = self.waiting.remotes_of(&self.repository_key(cx)?)?;
        let mut urls = remotes.iter().map(|remote| &remote.url);
        urls.find(|url| {
            let is_fetched_from =
                !url.contains("://") || url.starts_with("https://") || url.starts_with("ssh://");
            is_fetched_from
                && proofread_git::web_address(url).is_some_and(|web| is_under(&page, &web))
        })
        .cloned()
    }

    /// The files of the tree on this side that the review changes.
    pub(super) fn changed_paths(&self, side: Side, cx: &App) -> Vec<String> {
        let detail = self.detail.read(cx);
        let files = detail.comparison().map(Comparison::files);
        let versions = files.into_iter().flatten().filter_map(|file| {
            let version = side_of(file, side).version()?;
            self.raw_path(version.path())
        });
        // A forge can name what no tree holds, and then nothing is answered.
        let is_in_tree =
            |path: &String| path.split('/').all(|name| !matches!(name, "" | "." | ".."));
        versions.filter(is_in_tree).take(MOST_FIRST).collect()
    }

    /// The path in the tree of what the review shows as this.
    fn raw_path(&self, shown: &str) -> Option<String> {
        if self.active != Some(ActiveSource::Local) {
            return Some(shown.to_owned());
        }
        let path = FileHistoryPath::from_display(shown)?;
        String::from_utf8(path.raw().to_vec()).ok()
    }

    /// The path in the tree of a file of the review, which a local review shows
    /// with what cannot be read in it escaped.
    pub(super) fn path_in_tree(&self, path: &str, side: Side, cx: &App) -> Result<String, String> {
        let detail = self.detail.read(cx);
        let version = detail.comparison().and_then(|comparison| {
            let file = { comparison.files().iter() }.find(|file| file.path() == path)?;
            side_of(file, side).version()
        });
        let shown = version.map_or(path, |version| version.path());
        self.raw_path(shown).ok_or_else(|| {
            format!("Names in {shown} can't be looked up: its path is not text in UTF-8.")
        })
    }

    /// As the review would show it.
    pub(super) fn shown_path(&self, path: &str) -> String {
        if self.active == Some(ActiveSource::Local) {
            FileHistoryPath::from_raw(path).display().to_owned()
        } else {
            path.to_owned()
        }
    }

    /// The name the review has for the file that is at this path of the tree on
    /// one side, when it changes that file.
    pub(super) fn changed_file(&self, side: Side, path: &str, cx: &App) -> Option<String> {
        let shown = self.shown_path(path);
        let files = self.detail.read(cx).comparison()?.files();
        let file = files.iter().find(|file| {
            let version = side_of(file, side).version();
            version.is_some_and(|version| version.path() == shown)
        })?;
        Some(file.path().to_owned())
    }
}

fn is_commit(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The short id in the label of a revision: `main · a1b2c3d`.
fn short_id_in(label: &str) -> Option<String> {
    let is_id = |word: &&str| {
        (7..=40).contains(&word.len()) && word.bytes().all(|it| it.is_ascii_hexdigit())
    };
    let id = label.rsplit(' ').find(is_id)?;
    Some(id.chars().take(12).collect())
}

/// The web address of the repository that a page of a pull request is in.
fn repository_of(page: &str) -> Option<String> {
    let (host, path) = page.strip_prefix("https://")?.split_once('/')?;
    let (mut names, is_plain) = (path.split('/'), |name: &&str| {
        !name.is_empty() && !name.starts_with('.') && !name.contains(['?', '#', '%', '\\', '@'])
    });
    let owner = names.next().filter(is_plain)?;
    let name = names.next().filter(is_plain)?;
    // In a nested group the first two names are not the repository.
    let rest: Vec<&str> = names.collect();
    let number = match rest[..] {
        ["pull" | "pulls", number, ..] | ["-", "merge_requests", number, ..] => number,
        _ => return None,
    };
    let is_number = number.starts_with(|first: char| first.is_ascii_digit());
    let is_host = !host.is_empty() && !host.contains(['@', '?', '#']);
    (is_host && is_number).then(|| format!("https://{host}/{owner}/{name}"))
}

fn place_in(address: &str) -> &str {
    let path = address.trim_start_matches("https://").split_once('/');
    path.map_or(address, |(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(host: RepositoryHost) -> Files {
        Files::Held(Held {
            host,
            path: "/srv/one".into(),
            tree: "a1".repeat(20),
        })
    }

    fn pulled(open: Option<&str>) -> Files {
        Files::Pulled {
            commit: "a1".repeat(20),
            open: open.map(PathBuf::from),
            store: "/cache/one.git".into(),
            address: "https://github.com/octo/one.git".to_owned(),
        }
    }

    #[test]
    fn a_reviewer_is_told_where_code_is_read_and_all_that_is_allowed() {
        let remote = RepositoryHost::Remote {
            hosts: Arc::new(proofread_remote_client::RemoteHosts::new(
                crate::ssh_connector(),
            )),
            alias: proofread_remote_client::Alias::new("build-host").expect("a host"),
        };
        let own = "in a sandbox where there is one. If the project has a direnv environment, it \
                   is loaded first, outside the sandbox.";
        for (files, said, unsaid, sentences) in [
            (
                on(RepositoryHost::Local),
                vec!["on this computer", own, "your own reviews", "pull requests"],
                "Proofread downloads",
                4,
            ),
            (
                on(remote),
                vec![
                    "on build-host",
                    own,
                    "every review of this repository there",
                ],
                "this computer",
                4,
            ),
            (
                pulled(Some("/srv/one")),
                vec![
                    "Proofread downloads this code",
                    "on this computer, in a sandbox.",
                    "all pull requests",
                    "direnv environment is loaded outside the sandbox",
                    "read without one where there is none",
                ],
                "if the project has",
                4,
            ),
            (
                pulled(None),
                vec!["on this computer, in a sandbox.", "all pull requests"],
                "direnv",
                3,
            ),
        ] {
            let ground = Ground {
                repository: "/srv/one".to_owned(),
                name: "one".to_owned(),
                revision: None,
                checkout: None,
                isolation: Isolation::Preferred,
                files,
            };
            let words = ground.asking_words("gopls");
            for said in said.into_iter().chain(["gopls reads", "Settings."]) {
                assert!(words.contains(said), "{said:?} in {words}");
            }
            assert!(!words.contains(unsaid), "{unsaid:?} in {words}");
            assert_eq!(words.matches(". ").count(), sentences - 1, "{words}");
        }
    }

    #[test]
    fn a_label_gives_the_short_id_in_it() {
        for (label, id) in [
            ("a1b2c3d", Some("a1b2c3d")),
            ("feature · a1b2c3d", Some("a1b2c3d")),
            ("merge base · a1b2c3d", Some("a1b2c3d")),
            ("a1b2c3d · second parent", Some("a1b2c3d")),
            ("facade1 · a1b2c3d", Some("a1b2c3d")),
            ("Uncommitted changes", None),
            ("Index", None),
            ("", None),
        ] {
            assert_eq!(short_id_in(label).as_deref(), id, "{label}");
        }
    }

    #[test]
    fn the_repository_of_a_page_is_its_first_two_names() {
        for (page, address) in [
            (
                "https://github.com/octo/proofread/pull/12",
                Some("https://github.com/octo/proofread"),
            ),
            (
                "https://gitlab.example/team/app/-/merge_requests/1",
                Some("https://gitlab.example/team/app"),
            ),
            (
                "https://gitlab.example/team/apps/one/-/merge_requests/1",
                None,
            ),
            ("https://github.com/octo/proofread/issues/12", None),
            ("https://github.com/octo", None),
            ("https://github.com/octo/../x/pull/1", None),
            ("https://me@github.com/octo/x/pull/1", None),
            ("http://github.com/octo/x/pull/1", None),
            ("--upload-pack=x", None),
        ] {
            assert_eq!(repository_of(page).as_deref(), address, "{page}");
        }
        assert_eq!(
            place_in("https://github.com/octo/proofread"),
            "octo/proofread"
        );
    }

    #[test]
    fn only_a_whole_id_names_a_commit() {
        assert!(is_commit(&"a1".repeat(20)));
        for id in ["a1b2c3d", "main", "", &"g".repeat(40)] {
            assert!(!is_commit(id), "{id}");
        }
    }
}
