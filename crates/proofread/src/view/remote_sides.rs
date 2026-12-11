//! Content a remote review left unloaded, read when its file is opened.
//!
//! The helper keeps a commit or branch review's loaded content within one
//! frame; the sides after that arrive unloaded with a `ReadLater`. When the
//! reviewer is at such a file, or it is painted, this asks the helper for the
//! side by itself (`Request::ReadSide`) and shows the review again with the
//! text in it, where the reviewer is. A side that cannot be read stays as it
//! was, and is not asked for again.

use std::collections::{HashMap, HashSet};

use proofread_comparison::{ComparisonId, Content, FileId};
use proofread_remote_client::{ReviewSide, SideReview};

use super::*;

/// One side of one file of the comparison on screen.
type SideKey = (ComparisonId, FileId, ReviewSide);

/// The reads that are running, and the ones that failed.
#[derive(Default)]
pub(super) struct RemoteSides {
    reading: HashMap<SideKey, Task<()>>,
    failed: HashSet<SideKey>,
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
        let waiting: Vec<SideKey> = {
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
                    let later = of
                        .version()
                        .and_then(|version| version.content().as_unloaded())
                        .is_some_and(|unloaded| unloaded.later().is_some());
                    let key = (comparison.id().clone(), file.clone(), side);
                    if later
                        && !self.remote_sides.reading.contains_key(&key)
                        && !self.remote_sides.failed.contains(&key)
                    {
                        waiting.push(key);
                    }
                }
            }
            waiting
        };
        for key in waiting {
            if self.remote_sides.reading.len() >= READS_AT_ONCE {
                break;
            }
            let (_, file, side) = key.clone();
            let (host, path, review) = (host.clone(), path.clone(), review.clone());
            let finished = key.clone();
            let task = cx.spawn(async move |this, cx| {
                let content = cx
                    .background_spawn(async move {
                        host.read_side(&path, &review, &file, side)
                            .map_err(|problem| problem.message().to_owned())
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.finish_remote_side(finished, content, cx)
                })
                .ok();
            });
            self.remote_sides.reading.insert(key, task);
        }
    }

    /// Show the review again with the side the helper read, where the reviewer
    /// is: the same file and change, and a visit to the file goes on.
    fn finish_remote_side(
        &mut self,
        key: SideKey,
        content: Result<Content, String>,
        cx: &mut Context<Self>,
    ) {
        self.remote_sides.reading.remove(&key);
        let (comparison, file, side) = &key;
        let updated = content.ok().and_then(|content| {
            let detail = self.detail.read(cx);
            let shown = detail
                .comparison()
                .filter(|shown| shown.id() == comparison)?;
            let changed = shown.file(file)?;
            // A side that is no longer waiting, or that the helper could not
            // read either, is left as it is.
            let waiting = |of: &proofread_comparison::FileSide| {
                of.version()
                    .and_then(|version| version.content().as_unloaded())
                    .is_some_and(|unloaded| unloaded.later().is_some())
            };
            let (original, modified) = match side {
                ReviewSide::Original => (waiting(changed.original()).then_some(content), None),
                ReviewSide::Modified => (None, waiting(changed.modified()).then_some(content)),
            };
            if original.is_none() && modified.is_none() {
                return None;
            }
            Some(shown.with_file(changed.with_content(original, modified)))
        });
        let Some(updated) = updated else {
            self.remote_sides.failed.insert(key);
            cx.notify();
            return;
        };
        let position = self.detail.read(cx).position();
        self.detail.update(cx, |detail, cx| {
            if let Some(position) = position {
                detail.land_next_on(position);
            }
            detail.carry_visit_into(&updated);
            detail.show(&updated, cx);
        });
        cx.notify();
    }
}
