//! Content a remote review left unloaded, read when its file is opened.
//!
//! The helper keeps a commit or branch review's loaded content within one
//! frame; the sides after that arrive unloaded with a `ReadLater`. When the
//! reviewer is at such a file, or it is painted, this asks the helper for the
//! side by itself (`Request::ReadSide`) and shows the review again with the
//! text in it, where the reviewer is. A side that cannot be read says why
//! where its content would be, with Retry, and is not asked for again until
//! the reviewer retries or the repository is opened again. An answer for a
//! comparison that is no longer on screen is dropped: the side is asked for
//! again when its comparison is shown again.

use std::collections::HashMap;

use proofread_comparison::{ComparisonId, Content, FileId};
use proofread_remote_client::{ReviewSide, SideBlob, SideReview};
use proofread_ui_reader::detail::{FileNote, FileNotes};

use super::*;

/// One side of one file of the comparison on screen.
type SideKey = (ComparisonId, FileId, ReviewSide);

/// The reads that are running, and the ones that failed with why.
#[derive(Default)]
pub(super) struct RemoteSides {
    reading: HashMap<SideKey, Task<()>>,
    failed: HashMap<SideKey, String>,
}

impl RemoteSides {
    /// What the reader says of the files whose sides are being read or failed.
    pub(super) fn notes(&self) -> FileNotes {
        let mut notes = FileNotes::default();
        for (comparison, file, _) in self.reading.keys() {
            notes.insert((comparison.clone(), file.clone()), FileNote::BeingRead);
        }
        for ((comparison, file, _), problem) in &self.failed {
            notes.insert(
                (comparison.clone(), file.clone()),
                FileNote::Failed(problem.clone()),
            );
        }
        notes
    }

    /// Forget every read and failure: the repository is opened again.
    pub(super) fn forget(&mut self) {
        self.reading.clear();
        self.failed.clear();
    }

    /// Keep only the reads and failures of `shown`: a read for a comparison the
    /// reviewer left gives its slot up, and is asked for again when that
    /// comparison is shown again.
    fn keep_only(&mut self, shown: Option<&ComparisonId>) {
        self.reading
            .retain(|(comparison, _, _), _| Some(comparison) == shown);
        self.failed
            .retain(|(comparison, _, _), _| Some(comparison) == shown);
    }
}

/// Whether `side` is still waiting for its content to be read later.
fn waits(side: &proofread_comparison::FileSide) -> bool {
    side.version()
        .and_then(|version| version.content().as_unloaded())
        .is_some_and(|unloaded| unloaded.later().is_some())
}

/// The object `side` holds, as the review stated it, so the helper reads it
/// alone.
fn blob_of(side: &proofread_comparison::FileSide) -> Option<SideBlob> {
    let version = side.version()?;
    Some(SideBlob {
        id: version.identity()?.to_owned(),
        mode: version.mode().map(str::to_owned),
    })
}

/// Whether the helper's answer is itself content still left to read later: it
/// could not read the side either, and asking again would only loop.
fn read_nothing(content: &Content) -> bool {
    content
        .as_unloaded()
        .is_some_and(|unloaded| unloaded.later().is_some())
}

/// The most sides read at once: scrolling fast through a long review asks for
/// what is near the view, not for every file it passed.
const READS_AT_ONCE: usize = 3;

impl Proofread {
    /// The review the comparison on screen belongs to, as the helper reads it.
    fn side_review(&self, cx: &App) -> Option<SideReview> {
        if self.active != Some(ActiveSource::Local) {
            return None;
        }
        if let Some(branch) = self.review.branch.as_ref() {
            return Some(SideReview::Branch {
                request: branch.request().clone(),
            });
        }
        let outcome = self
            .local_outcome
            .as_ref()
            .filter(|outcome| outcome.shown)?;
        let oid = self
            .local
            .read(cx)
            .history_entries()
            .iter()
            .find(|entry| entry.comparison_id() == outcome.commit)?
            .oid()
            .to_owned();
        Some(SideReview::Commit {
            oid,
            base: outcome.base.clone(),
        })
    }

    /// Read the sides of the files near the view that the helper left unloaded.
    pub(super) fn read_shown_remote_sides(&mut self, cx: &mut Context<Self>) {
        let shown = self
            .detail
            .read(cx)
            .comparison()
            .map(|comparison| comparison.id().clone());
        let before = self.remote_sides.reading.len() + self.remote_sides.failed.len();
        self.remote_sides.keep_only(shown.as_ref());
        let forgot = self.remote_sides.reading.len() + self.remote_sides.failed.len() != before;
        self.ask_for_remote_sides(cx);
        if forgot {
            self.push_reader_plugin_inputs(cx);
        }
    }

    /// Start reads for the waiting sides near the view, up to the slots free.
    fn ask_for_remote_sides(&mut self, cx: &mut Context<Self>) {
        let host = self.local.read(cx).host().clone();
        if !host.is_remote() {
            return;
        }
        let Some(review) = self.side_review(cx) else {
            return;
        };
        let Some(path) = self
            .local
            .read(cx)
            .summary()
            .map(|summary| summary.path().to_path_buf())
        else {
            return;
        };
        let waiting: Vec<(SideKey, Option<SideBlob>)> = {
            let detail = self.detail.read(cx);
            let Some(comparison) = detail.comparison() else {
                return;
            };
            let mut waiting = Vec::new();
            for file in detail.files_near_the_view() {
                let Some(changed) = comparison.file(&file) else {
                    continue;
                };
                for (side, of) in [
                    (ReviewSide::Original, changed.original()),
                    (ReviewSide::Modified, changed.modified()),
                ] {
                    let key = (comparison.id().clone(), file.clone(), side);
                    if waits(of)
                        && !self.remote_sides.reading.contains_key(&key)
                        && !self.remote_sides.failed.contains_key(&key)
                    {
                        waiting.push((key, blob_of(of)));
                    }
                }
            }
            waiting
        };
        let mut started = false;
        for (key, blob) in waiting {
            if self.remote_sides.reading.len() >= READS_AT_ONCE {
                break;
            }
            let (_, file, side) = key.clone();
            let (host, path, review) = (host.clone(), path.clone(), review.clone());
            let finished = key.clone();
            let task = cx.spawn(async move |this, cx| {
                let content = cx
                    .background_spawn(async move {
                        host.read_side(&path, &review, &file, side, blob)
                            .map_err(|problem| problem.message().to_owned())
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.finish_remote_side(finished, content, cx)
                })
                .ok();
            });
            self.remote_sides.reading.insert(key, task);
            started = true;
        }
        if started {
            self.push_reader_plugin_inputs(cx);
        }
    }

    /// Ask again for every side that could not be read: the reviewer pressed
    /// Retry.
    pub(super) fn retry_remote_sides(&mut self, cx: &mut Context<Self>) {
        self.remote_sides.failed.clear();
        self.push_reader_plugin_inputs(cx);
        self.ask_for_remote_sides(cx);
    }

    /// Put the side the helper read in place, where the reviewer is: the same
    /// file and change, scroll and collapse, and a visit to the file goes on. A side
    /// that could not be read says why; the slot it held is given to the next
    /// side waiting.
    fn finish_remote_side(
        &mut self,
        key: SideKey,
        content: Result<Content, String>,
        cx: &mut Context<Self>,
    ) {
        // A read that was given up (its comparison left, or the repository
        // opened again) is not this one's to finish.
        if self.remote_sides.reading.remove(&key).is_none() {
            return;
        }
        let (comparison, file, side) = &key;
        let still_waiting = {
            let detail = self.detail.read(cx);
            detail
                .comparison()
                .filter(|shown| shown.id() == comparison)
                .and_then(|shown| shown.file(file))
                .is_some_and(|changed| match side {
                    ReviewSide::Original => waits(changed.original()),
                    ReviewSide::Modified => waits(changed.modified()),
                })
        };
        if still_waiting {
            match content {
                Err(problem) => {
                    self.remote_sides.failed.insert(key, problem);
                }
                Ok(content) if read_nothing(&content) => {
                    let host = self
                        .local
                        .read(cx)
                        .host()
                        .alias()
                        .map_or_else(|| "The host".to_owned(), ToString::to_string);
                    self.remote_sides
                        .failed
                        .insert(key, format!("{host} did not send this file's content."));
                }
                Ok(content) => self.show_remote_side(&key, content, cx),
            }
        }
        self.push_reader_plugin_inputs(cx);
        self.ask_for_remote_sides(cx);
        cx.notify();
    }

    /// Put `content` in the side `key` names of the comparison on screen.
    fn show_remote_side(&mut self, key: &SideKey, content: Content, cx: &mut Context<Self>) {
        let (_, file, side) = key;
        let updated = {
            let detail = self.detail.read(cx);
            let Some(shown) = detail.comparison() else {
                return;
            };
            let Some(changed) = shown.file(file) else {
                return;
            };
            let (original, modified) = match side {
                ReviewSide::Original => (Some(content), None),
                ReviewSide::Modified => (None, Some(content)),
            };
            shown.with_file(changed.with_content(original, modified))
        };
        // The file is put in place where the reviewer is; only a comparison the
        // reader cannot update that way is shown again.
        if self
            .detail
            .update(cx, |detail, cx| detail.fill_file(&updated, file, cx))
        {
            return;
        }
        let position = self.detail.read(cx).position();
        self.detail.update(cx, |detail, cx| {
            if let Some(position) = position {
                detail.land_next_on(position);
            }
            detail.carry_visit_into(&updated);
            detail.show(&updated, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::ReadLater;

    #[test]
    fn an_answer_still_left_to_read_later_ends_the_reads_of_its_side() {
        let later = Content::unloaded_to_read_later(ReadLater::new("b.txt", None));
        assert!(
            read_nothing(&later),
            "a side answered with nothing read is not asked for again"
        );
        assert!(!read_nothing(&Content::text("b\n")), "text is content");
    }

    #[test]
    fn a_failure_of_a_comparison_left_is_forgotten_and_says_why_while_shown() {
        let mut sides = RemoteSides::default();
        let shown = ComparisonId::new("c/1");
        let left = ComparisonId::new("c/2");
        for comparison in [&shown, &left] {
            sides.failed.insert(
                (
                    comparison.clone(),
                    FileId::new("b.txt"),
                    ReviewSide::Modified,
                ),
                "Can't reach test: the link dropped.".to_owned(),
            );
        }
        sides.keep_only(Some(&shown));
        let notes = sides.notes();
        assert_eq!(
            notes.len(),
            1,
            "only the comparison on screen keeps its failure"
        );
        assert_eq!(
            notes.get(&(shown, FileId::new("b.txt"))),
            Some(&FileNote::Failed(
                "Can't reach test: the link dropped.".to_owned()
            ))
        );
    }
}
