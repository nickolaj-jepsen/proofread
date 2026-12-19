use proofread_review::Content;

use super::account::Evidence;
use super::*;

#[derive(Clone, Debug)]
pub(crate) struct FileRead {
    generation: u64,
    comparison: ComparisonId,
    file: FileId,
    token_file: Option<TokenFile>,
    /// The path each side was asked for at, by side (`original`, `modified`).
    paths: Vec<(&'static str, String)>,
}

#[derive(Clone, Debug)]
pub(super) struct FileProblem {
    words: String,
    /// Whether an account, or another one, may be given the file.
    needs_account: bool,
}

impl From<String> for FileProblem {
    fn from(words: String) -> Self {
        Self {
            words,
            needs_account: false,
        }
    }
}

/// Without an account a file that may not be read is said not to exist.
fn needs_an_account(response: &ProviderResponse) -> bool {
    matches!(response.status, 401 | 403) || (response.status == 404 && !response.authenticated)
}

impl ForgeState {
    /// Lets the files be read again that were refused for want of an account.
    pub(super) fn forget_files_refused(&mut self) -> bool {
        let before = self.file_problems.len();
        self.file_problems
            .retain(|_, problem| !problem.needs_account);
        self.file_problems.len() < before
    }

    pub(super) fn forget_file_reads(&mut self) {
        self.file_reads.clear();
        self.file_problems.clear();
    }

    pub(crate) fn begin_file_read(
        &mut self,
        comparison: &ComparisonId,
        file: &FileId,
    ) -> Option<FetchJob> {
        let provider = self.selected.clone()?;
        let base = self.api_base(&provider)?;
        let changed = self.reviews.as_ref()?.comparison(comparison)?.file(file)?;
        let waiting = |side: &FileSide| {
            side.version()
                .and_then(|version| version.content().as_unloaded())
                .and_then(|unloaded| unloaded.later().cloned())
        };
        let sides: Vec<(&'static str, proofread_review::ReadLater)> = [
            ("original", waiting(changed.original())),
            ("modified", waiting(changed.modified())),
        ]
        .into_iter()
        .filter_map(|(name, later)| later.map(|later| (name, later)))
        .collect();
        let key = (comparison.as_str().to_owned(), file.as_str().to_owned());
        if sides.is_empty()
            || self.file_problems.contains_key(&key)
            || self
                .file_reads
                .iter()
                .any(|read| &read.comparison == comparison && &read.file == file)
        {
            return None;
        }
        // The paths were checked when the review was read; they are checked
        // again as requests, so nothing unchecked reaches the transport.
        let requests = sides
            .iter()
            .map(|(name, later)| {
                ProviderRequest::new(
                    name,
                    later.path(),
                    later.accept(),
                    BodyUse::Content,
                    &format!("the {name} side of {}", file.as_str()),
                )
            })
            .collect::<Result<Vec<_>, _>>();
        let requests = match requests {
            Ok(requests) => requests,
            Err(problem) => {
                self.file_problems.insert(key, problem.into());
                return None;
            }
        };
        self.generation = self.generation.wrapping_add(1).max(1);
        self.file_reads.push(FileRead {
            generation: self.generation,
            comparison: comparison.clone(),
            file: file.clone(),
            token_file: self.token_file_of(&provider),
            paths: sides
                .iter()
                .map(|(name, later)| (*name, later.path().to_owned()))
                .collect(),
        });
        Some(FetchJob {
            generation: self.generation,
            base,
            accounts: self.accounts.clone(),
            provider,
            entered: None,
            requests,
        })
    }

    pub(crate) fn files_being_read(&self) -> usize {
        self.file_reads.len()
    }

    pub(crate) fn files_in_reading(&self) -> impl Iterator<Item = (&ComparisonId, &FileId)> {
        self.file_reads
            .iter()
            .map(|read| (&read.comparison, &read.file))
    }

    pub(crate) fn file_problems(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.file_problems
            .iter()
            .map(|((comparison, file), problem)| {
                (comparison.as_str(), file.as_str(), problem.words.as_str())
            })
    }

    pub(crate) fn file_problem(&self, comparison: &ComparisonId, file: &FileId) -> Option<&str> {
        self.file_problems
            .get(&(comparison.as_str().to_owned(), file.as_str().to_owned()))
            .map(|problem| problem.words.as_str())
    }

    pub(crate) fn finish_file_read(
        &mut self,
        generation: u64,
        outcome: Result<Vec<ProviderResponse>, exchange::Unreachable>,
    ) -> bool {
        let Some(index) = self
            .file_reads
            .iter()
            .position(|read| read.generation == generation)
        else {
            return false;
        };
        let read = self.file_reads.remove(index);
        let title = self
            .selected
            .as_deref()
            .and_then(|provider| self.provider(provider))
            .map_or_else(|| "The service".to_owned(), |entry| entry.title.clone());
        let key = (
            read.comparison.as_str().to_owned(),
            read.file.as_str().to_owned(),
        );
        let path = read.file.as_str().to_owned();
        let responses = match outcome {
            Ok(responses) => {
                if let Some(provider) = self.selected.clone() {
                    let evidence = Evidence {
                        provider,
                        generation,
                        token_file: read.token_file,
                        request: None,
                    };
                    self.learn_from_answers(&evidence, &responses);
                }
                responses
            }
            Err(exchange::Unreachable(reason)) => {
                self.file_problems.insert(
                    key,
                    format!("Couldn't reach {title} to read {path}: {reason}.").into(),
                );
                return true;
            }
        };
        let mut contents: [Option<Content>; 2] = [None, None];
        for (slot, name) in ["original", "modified"].into_iter().enumerate() {
            let Some(response) = responses.iter().find(|response| response.id == name) else {
                continue;
            };
            if response.status != 200 {
                self.file_problems.insert(
                    key,
                    FileProblem {
                        words: format!(
                            "{title} would not give the content of {path} (HTTP {}), so it stays \
                             not loaded.",
                            response.status
                        ),
                        needs_account: needs_an_account(response),
                    },
                );
                return true;
            }
            contents[slot] = Some(proofread_forge_protocol::fetched_content(response));
        }
        // The review may have been replaced while this was read: only what is
        // still waiting at the path that was read is filled in.
        let still_waiting = self
            .reviews
            .as_ref()
            .and_then(|set| set.comparison(&read.comparison))
            .and_then(|comparison| comparison.file(&read.file))
            .is_some_and(|changed| {
                read.paths.iter().all(|(name, path)| {
                    let side = if *name == "original" {
                        changed.original()
                    } else {
                        changed.modified()
                    };
                    side.version()
                        .and_then(|version| version.content().as_unloaded())
                        .and_then(|unloaded| unloaded.later())
                        .is_some_and(|later| later.path() == path)
                })
            });
        if !still_waiting {
            return false;
        }
        let [original, modified] = contents;
        if let Some(loaded) = self
            .reviews
            .as_ref()
            .and_then(|set| set.with_file_content(&read.comparison, &read.file, original, modified))
        {
            self.reviews = Some(Arc::new(loaded));
            self.touch();
        }
        true
    }
}
