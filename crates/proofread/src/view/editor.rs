//! Opens the file being read in the reviewer's editor: what is on disk, at the
//! line the reviewer is at.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

use proofread_comparison::{Content, Side};
use proofread_editor::{NotInCheckout, file_in, launch, read_text};
use proofread_git::{FileHistoryPath, web_address};
use proofread_preferences::{EDITOR, EDITOR_COMMAND, EditorChoice};
use proofread_review::{FindingTarget, LineContext, line_in_text};

use super::settings_editor::{EDITOR_COMMAND_ROW, EDITOR_ROW};
use super::*;
use crate::editor::{Chosen, environment, path};
use crate::review_index::short_place;

/// A file on disk that is longer is opened without looking for the line in it.
const MAX_COMPARED: usize = 32 * 1024 * 1024;

/// Where the file being read is to be found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Sought {
    checkout: PathBuf,
    file: PathBuf,
    /// As the review shows it.
    name: String,
    is_deleted: bool,
}

impl Sought {
    fn find(&self) -> Result<PathBuf, String> {
        file_in(&self.checkout, &self.file).map_err(|why| {
            let name = &self.name;
            match why {
                NotInCheckout::Missing if self.is_deleted => {
                    format!("{name} is not on disk: the changes delete it.")
                }
                NotInCheckout::Missing => {
                    format!("{name} is not on disk. Another branch may be checked out.")
                }
                NotInCheckout::Outside => {
                    format!("{name} is not opened: it leads out of the checkout.")
                }
                NotInCheckout::NotAFile => format!("{name} is not an ordinary file."),
                NotInCheckout::Unreadable => format!("{name} could not be read on disk."),
            }
        })
    }
}

#[derive(Default)]
pub(super) struct EditorState {
    /// Why the file cannot be opened, as of the last look.
    seen: Option<(Sought, Option<String>)>,
    look: Option<(Sought, Task<()>)>,
    opening: Option<Task<()>>,
}

/// The version under review, to be told from what is on disk.
struct Reviewed {
    text: Arc<str>,
    line: Option<LineContext>,
}

/// The line to open and what is said then.
fn place_on_disk(
    reviewed: Option<&Reviewed>,
    on_disk: Option<&str>,
    line: Option<usize>,
    name: &str,
) -> (Option<usize>, Option<String>) {
    let Some((reviewed, on_disk)) = reviewed.zip(on_disk) else {
        return (line, None);
    };
    if reviewed.text.lines().eq(on_disk.lines()) {
        return (line, None);
    }
    let differs = format!("{name} on disk differs from the version under review.");
    let Some(anchor) = reviewed.line.as_ref() else {
        return (line, Some(differs));
    };
    match line_in_text(on_disk, anchor) {
        Some(found) => (
            Some(found),
            Some(format!("{differs} Opened it at line {found}.")),
        ),
        None => {
            let number = anchor.line();
            let said = format!("{differs} Line {number} was not found, so it may be another one.");
            (line, Some(said))
        }
    }
}

impl Proofread {
    /// The file being read, or why it cannot be on this device's disk.
    fn sought_file(&self, cx: &App) -> Result<Sought, String> {
        let detail = self.detail.read(cx);
        let file = detail
            .selected_file_id()
            .and_then(|id| detail.comparison()?.file(&id))
            .ok_or("Choose a file first.")?;
        let version = file.modified().version().or(file.original().version());
        let name = version.ok_or("Choose a file first.")?.path().to_owned();
        let local = self.local.read(cx);
        let summary = local.summary();
        let file_path = match &self.active {
            None | Some(ActiveSource::Sample) => {
                return Err("The sample review has no files on disk.".to_owned());
            }
            Some(ActiveSource::Forge { .. }) => {
                self.check_repository_of_pull_request(cx)?;
                PathBuf::from(&name)
            }
            // A local path is shown with what cannot be read in it escaped.
            Some(ActiveSource::Local) => FileHistoryPath::from_display(&name)
                .map(|path| PathBuf::from(OsStr::from_bytes(path.raw())))
                .ok_or_else(|| format!("{name} is no path of this repository."))?,
        };
        if let Some(host) = local.host().alias() {
            return Err(format!(
                "The files are on {}. Only those on this device can be opened.",
                host.as_str()
            ));
        }
        let checkout = summary
            .ok_or("Open a repository first.")?
            .workdir()
            .ok_or("This repository has no checkout, so its files are not on disk.")?;
        Ok(Sought {
            checkout: checkout.to_path_buf(),
            file: file_path,
            name,
            is_deleted: file.modified().is_missing(),
        })
    }

    /// Its files are only on disk if the repository open here is the same one.
    fn check_repository_of_pull_request(&self, cx: &App) -> Result<(), String> {
        let opened = self.extensions.read(cx).forge_opened_address();
        let (_, address) = opened.ok_or("This review has no files on disk.")?;
        let place = short_place(&address).unwrap_or_else(|| address.clone());
        let repository = place.split('#').next().unwrap_or(&place).to_owned();
        if self.local.read(cx).host().is_remote() {
            return Ok(());
        }
        let Some(key) = self.repository_key(cx) else {
            return Err(format!("Open your checkout of {repository} first."));
        };
        let Some(remotes) = self.waiting.remotes_of(&key) else {
            return Err(match self.waiting.remotes_problem(&key) {
                Some(problem) => format!("The remotes of this repository are not known: {problem}"),
                None => "The remotes of this repository are still being read.".to_owned(),
            });
        };
        let is_same = remotes
            .iter()
            .filter_map(|remote| web_address(&remote.url))
            .any(|remote| is_under(&address, &remote));
        match is_same {
            true => Ok(()),
            false => Err(format!(
                "The repository open here is not {repository}: none of its remotes is."
            )),
        }
    }

    pub(super) fn editor_unavailable(&self, cx: &App) -> Option<String> {
        match self.sought_file(cx) {
            Err(why) => Some(why),
            Ok(sought) => {
                let seen = self.editor.seen.as_ref();
                let (_, why) = seen.filter(|(file, _)| *file == sought)?;
                why.clone()
            }
        }
    }

    /// Whether the header offers it: once an editor is chosen, for a file that
    /// is there.
    pub(super) fn offers_the_editor(&self, cx: &App) -> bool {
        self.preferences.read(cx).get(&EDITOR).is_some() && self.editor_unavailable(cx).is_none()
    }

    /// Looks whether the file being read is on disk, when it is another file
    /// than the last time, or `again`.
    pub(super) fn look_for_file(&mut self, again: bool, cx: &mut Context<Self>) {
        let Ok(sought) = self.sought_file(cx) else {
            return;
        };
        let last = self.editor.look.as_ref().map(|(file, _)| file);
        if last == Some(&sought) && !again {
            return;
        }
        let file = sought.clone();
        let look = cx.spawn(async move |this, cx| {
            let read = file.clone();
            let why = cx.background_spawn(async move { read.find().err() }).await;
            this.update(cx, |this, cx| {
                let seen = Some((file, why));
                if this.editor.seen != seen {
                    this.editor.seen = seen;
                    cx.notify();
                }
            })
            .ok();
        });
        self.editor.look = Some((sought, look));
    }

    pub(super) fn open_in_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sought = match self.sought_file(cx) {
            Ok(sought) => sought,
            Err(why) => return self.say_of_editor(Some(why), cx),
        };
        let preferences = self.preferences.read(cx);
        let row = match preferences.get(&EDITOR) {
            None => Some(EDITOR_ROW),
            Some(EditorChoice::Command) if preferences.get(&EDITOR_COMMAND).is_none() => {
                Some(EDITOR_COMMAND_ROW)
            }
            Some(_) => None,
        };
        let Some(chosen) = Chosen::of(preferences).filter(|_| row.is_none()) else {
            return self.open_settings(row.map(Into::into), window, cx);
        };
        let detail = self.detail.read(cx);
        let line = detail.line_to_open(cx);
        let reviewed = detail.selected_file_id().and_then(|id| {
            let comparison = detail.comparison()?;
            let file = comparison.file(&id)?;
            let Content::Text(text) = file.modified().version()?.content() else {
                return None;
            };
            let target =
                line.and_then(|line| FindingTarget::line(comparison, &id, Side::Modified, line));
            let line = match target {
                Some(FindingTarget::Line(_, context)) => Some(context),
                _ => None,
            };
            Some(Reviewed {
                text: text.clone(),
                line,
            })
        });
        let environment = environment(cx);
        self.say_of_editor(None, cx);
        let opening = cx.background_spawn(async move {
            let file = sought.find()?;
            let on_disk = reviewed
                .as_ref()
                .and_then(|_| read_text(&file, MAX_COMPARED));
            let (line, said) =
                place_on_disk(reviewed.as_ref(), on_disk.as_deref(), line, &sought.name);
            let start = chosen.start(path(&environment), &file, line)?;
            launch(&start, &environment).map_err(|why| why.to_string())?;
            Ok::<_, String>(said)
        });
        self.editor.opening = Some(cx.spawn(async move |this, cx| {
            let said = opening.await.unwrap_or_else(Some);
            this.update(cx, |this, cx| {
                this.say_of_editor(said, cx);
                this.look_for_file(true, cx);
            })
            .ok();
        }));
    }

    fn say_of_editor(&mut self, said: Option<String>, cx: &mut Context<Self>) {
        self.detail
            .update(cx, |detail, cx| detail.set_editor_note(said, cx));
    }
}

/// Whether a page of a forge belongs to the repository at this address.
fn is_under(page: &str, repository: &str) -> bool {
    let plain = |address: &str| {
        let address = address.trim_end_matches('/').to_ascii_lowercase();
        address.replacen("://www.", "://", 1)
    };
    plain(page)
        .strip_prefix(&plain(repository))
        .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "a\nb\nc\nd\ne\nf\ng\n";

    fn reviewed(line: usize) -> Reviewed {
        let lines: Vec<String> = TEXT.lines().map(str::to_owned).collect();
        let around = |range: std::ops::Range<usize>| lines[range].to_vec();
        let at = line - 1;
        Reviewed {
            text: TEXT.into(),
            line: Some(LineContext::new(
                Side::Modified,
                line,
                lines[at].clone(),
                around(at.saturating_sub(2)..at),
                around(at + 1..(at + 3).min(lines.len())),
            )),
        }
    }

    #[test]
    fn the_line_is_found_again_in_a_file_that_differs() {
        let place = |on_disk: &str| place_on_disk(Some(&reviewed(4)), Some(on_disk), Some(4), "x");
        assert_eq!(place(TEXT), (Some(4), None));
        assert_eq!(place(&TEXT.replace('\n', "\r\n")), (Some(4), None));
        let (line, said) = place(&format!("new\nnew\n{TEXT}"));
        assert_eq!(line, Some(6));
        assert!(said.is_some_and(|said| said.contains("line 6")));
        for other in [format!("{TEXT}{TEXT}"), "other\n".to_owned()] {
            let (line, said) = place(&other);
            assert_eq!(line, Some(4), "{other:?}");
            assert!(said.is_some_and(|said| said.contains("Line 4 was not found")));
        }
    }

    #[test]
    fn what_cannot_be_compared_is_not_said_to_differ() {
        assert_eq!(
            place_on_disk(None, Some("x"), Some(4), "x"),
            (Some(4), None)
        );
        assert_eq!(
            place_on_disk(Some(&reviewed(4)), None, Some(4), "x"),
            (Some(4), None)
        );
    }

    #[test]
    fn a_pull_request_is_under_its_own_repository_alone() {
        let page = "https://GitHub.com/octo/proofread/pull/12";
        assert!(is_under(page, "https://github.com/octo/proofread"));
        assert!(is_under(page, "https://www.github.com/Octo/Proofread/"));
        for other in [
            "https://github.com/octo/proof",
            "https://github.com/octocat/proofread",
            "https://example.com/octo/proofread",
            "https://github.com/octo/proofread/pull/12",
        ] {
            assert!(!is_under(page, other), "{other}");
        }
    }

    #[test]
    fn a_file_that_is_not_there_is_named_with_the_reason() {
        let directory = tempfile::tempdir().expect("a temporary directory");
        let mut sought = Sought {
            checkout: directory.path().to_owned(),
            file: "src/a.rs".into(),
            name: "src/a.rs".to_owned(),
            is_deleted: false,
        };
        assert!(
            sought
                .find()
                .is_err_and(|why| why.contains("Another branch"))
        );
        sought.is_deleted = true;
        assert!(sought.find().is_err_and(|why| why.contains("delete it")));
    }
}
