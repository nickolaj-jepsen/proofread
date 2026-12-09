//! Reading a file's content when the reviewer opens the file.
//!
//! A provider may list every file of a large review without reading any of its
//! content: it declares a side as `{later: {path, accept?}}` (see the forge
//! module), and the side arrives as text *not loaded yet*, with the path to read
//! it from and the content identity the provider declared for it. Nothing is
//! read until the reviewer opens that file; then the host follows the path
//! itself, with the same rules and the same account as any fetch (a read-only
//! `GET` of an origin-relative path, attached to the provider's API address),
//! and the opened review holds the file's content from then on.
//!
//! The provider is not asked again: it already said, in its answer, where each
//! side lives. What the host reads is bounded like any file side: a side over
//! the retained size is described as not loaded with its real size.

use proofread_review::Content;

use super::*;

/// One file whose sides are being read.
#[derive(Clone, Debug)]
pub(crate) struct FileRead {
    generation: u64,
    comparison: ComparisonId,
    file: FileId,
    /// The path each side was asked for at, by side (`original`, `modified`).
    paths: Vec<(&'static str, String)>,
}

impl ForgeState {
    /// Forgets the reads and refusals of the review that was on screen.
    pub(super) fn forget_file_reads(&mut self) {
        self.file_reads.clear();
        self.file_problems.clear();
    }

    /// The requests that read what `file` of `comparison` still has to be read,
    /// when the opened review holds such a file and nothing is reading it yet.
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
                self.file_problems.insert(key, problem);
                return None;
            }
        };
        self.generation = self.generation.wrapping_add(1).max(1);
        let token = self
            .accounts
            .as_ref()
            .and_then(|accounts| accounts.token(&provider));
        self.file_reads.push(FileRead {
            generation: self.generation,
            comparison: comparison.clone(),
            file: file.clone(),
            paths: sides
                .iter()
                .map(|(name, later)| (*name, later.path().to_owned()))
                .collect(),
        });
        Some(FetchJob {
            generation: self.generation,
            base,
            token,
            requests,
        })
    }

    /// How many files' content is being read now.
    pub(crate) fn files_being_read(&self) -> usize {
        self.file_reads.len()
    }

    /// Whether a file's content is being read now.
    pub(crate) fn file_is_being_read(&self, comparison: &ComparisonId, file: &FileId) -> bool {
        self.file_reads
            .iter()
            .any(|read| &read.comparison == comparison && &read.file == file)
    }

    /// Why a file's content could not be read, when it could not.
    pub(crate) fn file_problem(&self, comparison: &ComparisonId, file: &FileId) -> Option<&str> {
        self.file_problems
            .get(&(comparison.as_str().to_owned(), file.as_str().to_owned()))
            .map(String::as_str)
    }

    /// Takes what a read of a file's content found. Returns whether the opened
    /// review now holds that content (or a refusal to show).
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
            Ok(responses) => responses,
            Err(exchange::Unreachable(reason)) => {
                self.file_problems.insert(
                    key,
                    format!("Couldn't reach {title} to read {path}: {reason}."),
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
                    format!(
                        "{title} would not give the content of {path} (HTTP {}), so it stays \
                         not loaded.",
                        response.status
                    ),
                );
                return true;
            }
            contents[slot] = Some(read_content(response));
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
            self.reviews = Some(loaded);
            self.touch();
        }
        true
    }
}

/// What one side's response holds, as review content: text, opaque bytes, or a
/// description of a side too large to keep.
fn read_content(response: &ProviderResponse) -> Content {
    let Some(body) = response.body.as_deref() else {
        return Content::unloaded_unknown_size(Content::TEXT_MEDIA_TYPE, Content::TEXT_SCHEMA);
    };
    let text = std::str::from_utf8(body).ok();
    let (media, schema) = match text {
        Some(_) => (Content::TEXT_MEDIA_TYPE, Content::TEXT_SCHEMA),
        None => (BLOB_MEDIA, BLOB_SCHEMA),
    };
    if body.len() > MAX_SIDE_BYTES {
        return Content::unloaded(media, schema, body.len() as u64);
    }
    match text {
        Some(text) => Content::text(text),
        None => Content::artifact(media, schema, body.to_vec()),
    }
}
