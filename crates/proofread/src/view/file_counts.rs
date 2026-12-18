use std::collections::HashMap;

use proofread_git::MAX_FILE_COUNTS;

use super::*;

/// How many files each commit changed, read for the rows on screen only. A
/// commit's count never changes, so it is kept for as long as the window.
#[derive(Default)]
pub(super) struct FileCounts {
    /// `None` is a count that could not be read, and is not asked for again.
    known: HashMap<String, Option<usize>>,
    reading: Option<Task<()>>,
}

impl FileCounts {
    pub(super) fn of(&self, commit: &str) -> Option<usize> {
        self.known.get(commit).copied().flatten()
    }

    /// The commits still to be counted, while no count is being read: the next
    /// frame after it lands asks for the rows on screen by then.
    pub(super) fn missing<'a>(&self, commits: impl Iterator<Item = &'a str>) -> Vec<String> {
        if self.reading.is_some() {
            return Vec::new();
        }
        commits
            .filter(|commit| !self.known.contains_key(*commit))
            .take(MAX_FILE_COUNTS)
            .map(str::to_owned)
            .collect()
    }
}

impl Proofread {
    pub(super) fn count_files(&mut self, commits: Vec<String>, cx: &mut Context<Self>) {
        if commits.is_empty() || self.file_counts.reading.is_some() {
            return;
        }
        let local = self.local.read(cx);
        let Some(summary) = local.summary() else {
            return;
        };
        let (path, host) = (summary.path().to_path_buf(), local.host().clone());
        self.file_counts.reading = Some(cx.spawn(async move |this, cx| {
            let (commits, counts) = cx
                .background_spawn(async move {
                    let counts = host.count_files(&path, &commits).unwrap_or_default();
                    (commits, counts)
                })
                .await;
            this.update(cx, |this, cx| {
                let counts = counts.into_iter().chain(std::iter::repeat(None));
                this.file_counts
                    .known
                    .extend(commits.into_iter().zip(counts));
                this.file_counts.reading = None;
                cx.notify();
            })
            .ok();
        }));
    }
}
