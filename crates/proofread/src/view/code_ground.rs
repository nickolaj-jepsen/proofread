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
                let comparison = self.detail.read(cx).comparison()?;
                let mut sides = [comparison.original(), comparison.modified()].into_iter();
                let has_none = sides.all(|side| tree_in(side.id()).is_none());
                has_none.then(|| NO_TREE.to_owned())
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

    /// The path in the tree of a file of the review, which a local review shows
    /// with what cannot be read in it escaped.
    pub(super) fn path_in_tree(&self, path: &str, side: Side, cx: &App) -> Result<String, String> {
        let detail = self.detail.read(cx);
        let version = detail.comparison().and_then(|comparison| {
            let file = { comparison.files().iter() }.find(|file| file.path() == path)?;
            side_of(file, side).version()
        });
        let shown = version.map_or(path, |version| version.path());
        if self.active != Some(ActiveSource::Local) {
            return Ok(shown.to_owned());
        }
        FileHistoryPath::from_display(shown)
            .and_then(|path| String::from_utf8(path.raw().to_vec()).ok())
            .ok_or_else(|| {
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
    let is_host = !host.is_empty() && !host.contains(['@', '?', '#']);
    is_host.then(|| format!("https://{host}/{owner}/{name}"))
}

fn place_in(address: &str) -> &str {
    let path = address.trim_start_matches("https://").split_once('/');
    path.map_or(address, |(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;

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
