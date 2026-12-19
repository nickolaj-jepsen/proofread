use proofread_review_discussion::{ThreadComment, ThreadId, ThreadSet};

use super::commits::ForgeCommits;
use super::*;
use crate::unseen::UnseenChecks;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeThreads {
    Unsupported,
    Loading,
    Loaded(ThreadSet),
    Failed(ForgeFailure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedReply {
    thread: ThreadId,
    text: String,
    destination: String,
    account: Option<String>,
    method: String,
    api: String,
    path: String,
    body: String,
    accept: Option<String>,
}

impl PreparedReply {
    pub fn thread(&self) -> &ThreadId {
        &self.thread
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn destination(&self) -> &str {
        &self.destination
    }

    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    pub fn api(&self) -> &str {
        &self.api
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn body(&self) -> &str {
        &self.body
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeWrite {
    Preparing {
        thread: ThreadId,
    },
    PrepareFailed {
        thread: ThreadId,
        failure: ForgeFailure,
    },
    Confirm(PreparedReply),
    Sending {
        thread: ThreadId,
    },
    Accepted {
        thread: ThreadId,
        comment: Option<ThreadComment>,
    },
    NotPosted {
        thread: ThreadId,
        why: String,
    },
    Unknown {
        thread: ThreadId,
        why: String,
    },
}

impl ForgeWrite {
    pub fn thread(&self) -> &ThreadId {
        match self {
            Self::Preparing { thread }
            | Self::PrepareFailed { thread, .. }
            | Self::Sending { thread }
            | Self::Accepted { thread, .. }
            | Self::NotPosted { thread, .. }
            | Self::Unknown { thread, .. } => thread,
            Self::Confirm(prepared) => &prepared.thread,
        }
    }
}

pub(crate) type PreparedWrite = proofread_forge_protocol::PreparedWrite;

#[derive(Clone, Debug)]
pub(crate) struct Job {
    pub(crate) request: ForgeRequest,
    pub(crate) responses: Vec<ProviderResponse>,
    pub(crate) round: u32,
    pub(crate) fetching: bool,
    pub(crate) answered: bool,
    /// The token file it was last sent with.
    pub(super) token_file: Option<TokenFile>,
}

impl Job {
    pub(super) fn new(request: ForgeRequest, responses: Vec<ProviderResponse>) -> Self {
        Self {
            request,
            responses,
            round: 0,
            fetching: false,
            answered: false,
            token_file: None,
        }
    }
}

pub(crate) struct SendJob {
    pub(crate) generation: u64,
    pub(crate) base: String,
    pub(crate) accounts: Option<AccountStore>,
    pub(crate) provider: String,
    pub(crate) request: exchange::WriteRequest,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    Threads,
    Write,
    Revisions,
    Update,
    Submit,
    Commits,
    Waiting,
    BranchPull,
    Act,
    Account,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyRefusal {
    AccountRequired,
    Unavailable(String),
}

impl ForgeState {
    pub(super) fn forget_discussion(&mut self) {
        self.forget_reads();
        self.cancel_submission();
    }

    pub(super) fn forget_reads(&mut self) {
        self.touch();
        self.threads = None;
        self.threads_job = None;
        self.write = None;
        self.write_job = None;
        self.forget_acts();
        self.forget_revisions();
        self.forget_file_reads();
        self.forget_commits();
    }

    /// A number that changes whenever the discussion or the reply does, so a
    /// reader can tell cheaply that it must look again.
    pub(crate) fn discussion_revision(&self) -> u64 {
        self.discussion_revision
    }

    pub(super) fn touch(&mut self) {
        self.discussion_revision = self.discussion_revision.wrapping_add(1);
    }

    pub(crate) fn threads(&self) -> Option<&ForgeThreads> {
        self.threads.as_ref()
    }

    pub(crate) fn write(&self) -> Option<&ForgeWrite> {
        self.write.as_ref()
    }

    pub(super) fn opened_url(&self) -> Option<(String, String)> {
        match self.last_open.as_ref()? {
            (provider, ForgeOperation::Open { url, .. }) => Some((provider.clone(), url.clone())),
            _ => None,
        }
    }

    pub(super) fn begin_threads_after_open(&mut self) {
        let Some((provider, _)) = self.opened_url() else {
            return;
        };
        let opening = self
            .request
            .as_ref()
            .is_some_and(|request| matches!(request.operation, ForgeOperation::Open { .. }));
        if !opening || self.reviews.is_none() {
            return;
        }
        if !self
            .provider(&provider)
            .is_some_and(|entry| entry.supports(ForgeCapability::Threads))
        {
            self.threads = Some(ForgeThreads::Unsupported);
            self.touch();
            return;
        }
        self.request_threads();
    }

    pub(crate) fn request_threads(&mut self) -> bool {
        self.touch();
        let Some((provider, url)) = self.opened_url() else {
            return false;
        };
        let Some(review) = self
            .reviews
            .as_ref()
            .and_then(|set| set.reviews().first())
            .map(|review| review.metadata().id().clone())
        else {
            return false;
        };
        let Some(declared) = self.provider(&provider) else {
            return false;
        };
        if !declared.supports(ForgeCapability::Threads) {
            self.threads = Some(ForgeThreads::Unsupported);
            return false;
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.threads = Some(ForgeThreads::Loading);
        self.threads_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Threads { url, review },
            },
            Vec::new(),
        ));
        true
    }

    /// Reads the threads again while those that were read stay on show.
    pub(crate) fn reread_threads(&mut self) -> bool {
        let held = self.threads.take();
        let asked = self.request_threads();
        if matches!(held, Some(ForgeThreads::Loaded(_))) && (asked || self.threads.is_none()) {
            self.threads = held;
        }
        asked
    }

    pub(crate) fn prepare_reply(
        &mut self,
        thread: &ThreadId,
        root: &str,
        text: &str,
    ) -> Result<(), ReplyRefusal> {
        let Some((provider, url)) = self.opened_url() else {
            return Err(ReplyRefusal::Unavailable(
                "There is no opened pull request to reply in.".to_owned(),
            ));
        };
        let Some(declared) = self.provider(&provider) else {
            return Err(ReplyRefusal::Unavailable(
                "The provider is not loaded.".to_owned(),
            ));
        };
        if !declared.supports(ForgeCapability::Reply) {
            return Err(ReplyRefusal::Unavailable(format!(
                "{} does not take replies from Proofread.",
                declared.title
            )));
        }
        if !self.account_connected(&provider) {
            return Err(ReplyRefusal::AccountRequired);
        }
        if matches!(
            self.write,
            Some(ForgeWrite::Sending { .. } | ForgeWrite::Preparing { .. })
        ) {
            return Err(ReplyRefusal::Unavailable(
                "A reply is already being sent.".to_owned(),
            ));
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.touch();
        self.generation = self.generation.wrapping_add(1).max(1);
        self.write = Some(ForgeWrite::Preparing {
            thread: thread.clone(),
        });
        self.write_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Reply {
                    url,
                    root: root.to_owned(),
                    text: text.to_owned(),
                },
            },
            Vec::new(),
        ));
        Ok(())
    }

    pub(crate) fn cancel_write(&mut self) {
        self.touch();
        if !matches!(self.write, Some(ForgeWrite::Sending { .. })) {
            self.write = None;
            self.write_job = None;
        }
    }

    pub(super) fn slot_of(&self, generation: u64) -> Option<Slot> {
        if self
            .threads_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Threads)
        } else if self
            .write_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Write)
        } else if self
            .revisions_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Revisions)
        } else if self
            .update_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Update)
        } else if self
            .submit
            .job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Submit)
        } else if self
            .commits_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Commits)
        } else if self
            .waiting_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Waiting)
        } else if self
            .branch_pull_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::BranchPull)
        } else if self
            .acts
            .job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Act)
        } else if self
            .account
            .job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Account)
        } else {
            None
        }
    }

    pub(super) fn job(&self, slot: Slot) -> Option<&Job> {
        match slot {
            Slot::Threads => self.threads_job.as_ref(),
            Slot::Write => self.write_job.as_ref(),
            Slot::Revisions => self.revisions_job.as_ref(),
            Slot::Update => self.update_job.as_ref(),
            Slot::Submit => self.submit.job.as_ref(),
            Slot::Commits => self.commits_job.as_ref(),
            Slot::Waiting => self.waiting_job.as_ref(),
            Slot::BranchPull => self.branch_pull_job.as_ref(),
            Slot::Act => self.acts.job.as_ref(),
            Slot::Account => self.account.job.as_ref(),
        }
    }

    fn job_mut(&mut self, slot: Slot) -> Option<&mut Job> {
        match slot {
            Slot::Threads => self.threads_job.as_mut(),
            Slot::Write => self.write_job.as_mut(),
            Slot::Revisions => self.revisions_job.as_mut(),
            Slot::Update => self.update_job.as_mut(),
            Slot::Submit => self.submit.job.as_mut(),
            Slot::Commits => self.commits_job.as_mut(),
            Slot::Waiting => self.waiting_job.as_mut(),
            Slot::BranchPull => self.branch_pull_job.as_mut(),
            Slot::Act => self.acts.job.as_mut(),
            Slot::Account => self.account.job.as_mut(),
        }
    }

    pub(crate) fn is_side_generation(&self, generation: u64) -> bool {
        self.slot_of(generation).is_some()
    }

    pub(crate) fn responses_of(&self, generation: u64) -> &[ProviderResponse] {
        match self.slot_of(generation) {
            Some(slot) => self.job(slot).map_or(&[], |job| job.responses.as_slice()),
            None => &self.responses,
        }
    }

    pub(crate) fn side_requests(&self, provider: &str, token: u64) -> Vec<ForgeRequest> {
        if self
            .provider(provider)
            .is_none_or(|entry| entry.session != token)
        {
            return Vec::new();
        }
        [
            Slot::Threads,
            Slot::Write,
            Slot::Revisions,
            Slot::Update,
            Slot::Submit,
            Slot::Commits,
            Slot::Waiting,
            Slot::BranchPull,
            Slot::Act,
            Slot::Account,
        ]
        .into_iter()
        .filter_map(|slot| self.job(slot))
        .filter(|job| !job.fetching && !job.answered && job.request.provider == provider)
        .map(|job| job.request.clone())
        .collect()
    }

    /// Those that are answered while nobody sees the window: what `checks` ask
    /// for, and what had begun by request `left_at`.
    pub(crate) fn unseen_requests(
        &self,
        provider: &str,
        token: u64,
        checks: UnseenChecks,
        left_at: u64,
    ) -> Vec<ForgeRequest> {
        let mut requests = self.side_requests(provider, token);
        requests.retain(|request| {
            let is_on = match self.slot_of(request.generation) {
                Some(Slot::Revisions) => checks.revisions,
                Some(Slot::Waiting) => checks.waiting,
                _ => return false,
            };
            is_on || request.generation <= left_at
        });
        requests
    }

    pub(crate) fn last_request(&self) -> u64 {
        self.generation
    }

    pub(crate) fn is_session(&self, provider: &str, token: u64) -> bool {
        self.provider(provider)
            .is_some_and(|entry| entry.session == token)
    }

    pub(crate) fn begin_side_fetch(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        requests: Vec<ProviderRequest>,
    ) -> Option<FetchJob> {
        let slot = self.slot_of(generation)?;
        let declared = self.provider(provider)?;
        if declared.session != token {
            return None;
        }
        let title = declared.title.clone();
        let base = self.api_base(provider);
        let job = self.job(slot)?;
        if job.request.provider != provider || job.fetching {
            return None;
        }
        let problem = if job.round >= MAX_ROUNDS {
            Some(format!(
                "{title} did not finish after {} rounds of requests.",
                MAX_ROUNDS
            ))
        } else if requests
            .iter()
            .any(|request| job.responses.iter().any(|seen| seen.id == request.id()))
        {
            Some("The provider repeated a request id from an earlier round.".to_owned())
        } else if base.is_none() {
            Some(format!(
                "{title} declared no API address for the host to use."
            ))
        } else {
            None
        };
        if let Some(problem) = problem {
            self.fail_side(
                generation,
                ForgeFailure::new(ForgeFailureKind::Other, problem),
            );
            return None;
        }
        let token_file = self.token_file_of(provider);
        let job = self.job_mut(slot)?;
        job.fetching = true;
        job.token_file = token_file;
        let entered = self.entered_token(generation);
        Some(FetchJob {
            generation,
            base: base?,
            accounts: self.accounts.clone(),
            provider: provider.to_owned(),
            entered,
            requests,
        })
    }

    pub(super) fn finish_side_fetch(
        &mut self,
        generation: u64,
        outcome: Result<Vec<ProviderResponse>, exchange::Unreachable>,
    ) -> bool {
        let Some(slot) = self.slot_of(generation) else {
            return false;
        };
        match outcome {
            Ok(responses) => {
                if slot == Slot::Account
                    && is_refused(&responses)
                    && let Some(job) = self.job(slot)
                {
                    // Not the provider's to judge: a token the forge does not
                    // take is never kept.
                    let why = format!("{} refused this token (HTTP 401).", job.request.title);
                    self.fail_account(&ForgeFailure::new(ForgeFailureKind::AccountRejected, why));
                    return true;
                }
                if let Some(evidence) = self.evidence_of(slot) {
                    self.learn_from_answers(&evidence, &responses);
                }
                let Some(job) = self.job_mut(slot) else {
                    return false;
                };
                if !job.fetching {
                    return false;
                }
                job.responses.extend(responses);
                job.round += 1;
                job.fetching = false;
            }
            Err(exchange::Unreachable(reason)) => {
                let title = self
                    .job(slot)
                    .map_or_else(|| "the service".to_owned(), |job| job.request.title.clone());
                self.fail_side(
                    generation,
                    ForgeFailure::new(
                        ForgeFailureKind::Unreachable,
                        format!("Couldn't reach {title}: {reason}."),
                    ),
                );
            }
        }
        true
    }

    pub(crate) fn fail_side(&mut self, generation: u64, failure: ForgeFailure) -> bool {
        self.touch();
        if let Some(slot) = self.slot_of(generation)
            && let Some(evidence) = self.evidence_of(slot)
        {
            self.learn_from(&evidence, &failure);
        }
        match self.slot_of(generation) {
            Some(Slot::Account) => {
                self.fail_account(&failure);
                true
            }
            Some(Slot::Threads) => {
                self.threads_job = None;
                // Threads read before and still shown are better than none.
                if !matches!(self.threads, Some(ForgeThreads::Loaded(_))) {
                    self.threads = Some(ForgeThreads::Failed(failure));
                }
                self.unknown_acts_stay_unknown();
                true
            }
            Some(Slot::Write) => {
                if let Some(ForgeWrite::Preparing { thread }) = &self.write {
                    self.write = Some(ForgeWrite::PrepareFailed {
                        thread: thread.clone(),
                        failure,
                    });
                    self.write_job = None;
                } else if matches!(self.write, Some(ForgeWrite::Sending { .. })) {
                    // The reply went out; only reading back what it created
                    // failed.
                    if let Some(ForgeWrite::Sending { thread }) = self.write.take() {
                        self.write = Some(ForgeWrite::Accepted {
                            thread,
                            comment: None,
                        });
                    }
                    self.write_job = None;
                    self.reread_threads();
                }
                true
            }
            Some(Slot::Revisions) => {
                self.revisions_job = None;
                self.revision_check = Some(RevisionCheck::Failed(failure));
                true
            }
            Some(Slot::Update) => {
                self.update_job = None;
                self.staged = None;
                self.update_state = Some(ForgeUpdate::Failed(failure));
                true
            }
            Some(Slot::Submit) => {
                self.fail_submission(failure);
                true
            }
            Some(Slot::Commits) => {
                self.commits_job = None;
                self.commits = Some(ForgeCommits::Failed(failure));
                true
            }
            Some(Slot::Waiting) => {
                self.waiting_job = None;
                if let Some(read) = self.waiting.as_mut() {
                    read.state = ForgeWaiting::Failed(failure);
                }
                true
            }
            Some(Slot::Act) => {
                self.fail_act(&failure);
                true
            }
            Some(Slot::BranchPull) => {
                self.branch_pull_job = None;
                if let Some(read) = self.branch_pull.as_mut() {
                    read.state = ForgeBranchPull::Failed(failure);
                }
                true
            }
            None => false,
        }
    }

    pub(super) fn live(&self, token: u64, generation: u64, provider: &str) -> Option<Slot> {
        let slot = self.slot_of(generation)?;
        let session_ok = self
            .provider(provider)
            .is_some_and(|entry| entry.session == token);
        let provider_ok = self
            .job(slot)
            .is_some_and(|job| job.request.provider == provider);
        (session_ok && provider_ok).then_some(slot)
    }

    pub(crate) fn store_threads(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        set: ThreadSet,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Threads) {
            return false;
        }
        self.touch();
        if let Some(job) = self.threads_job.as_mut() {
            job.answered = true;
        }
        self.learn_answered(Slot::Threads);
        self.threads = Some(ForgeThreads::Loaded(set));
        self.settle_unknown_acts();
        true
    }

    pub(crate) fn store_prepared(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        prepared: PreparedWrite,
    ) -> bool {
        match self.live(token, generation, provider) {
            Some(Slot::Write) => {}
            Some(Slot::Submit) => return self.store_prepared_submission(prepared),
            Some(Slot::Act) => return self.store_prepared_act(&prepared),
            _ => return false,
        }
        self.touch();
        let Some(ForgeWrite::Preparing { thread }) = self.write.clone() else {
            return false;
        };
        let Some(job) = self.write_job.as_mut() else {
            return false;
        };
        let ForgeOperation::Reply { text, .. } = &job.request.operation else {
            return false;
        };
        let text = text.clone();
        job.answered = true;
        let api = self.api_base(provider).unwrap_or_default();
        self.write = Some(ForgeWrite::Confirm(PreparedReply {
            thread,
            text,
            destination: prepared.destination().to_owned(),
            account: prepared.account().map(str::to_owned),
            method: "POST".to_owned(),
            api,
            path: prepared.path().to_owned(),
            body: prepared.body().to_string(),
            accept: prepared.accept().map(str::to_owned),
        }));
        true
    }

    pub(crate) fn confirm_write(&mut self) -> Option<SendJob> {
        self.touch();
        let Some(ForgeWrite::Confirm(prepared)) = self.write.clone() else {
            return None;
        };
        let job = self.write_job.as_ref()?;
        let provider = job.request.provider.clone();
        let generation = job.request.generation;
        let base = self.api_base(&provider)?;
        self.write = Some(ForgeWrite::Sending {
            thread: prepared.thread.clone(),
        });
        let token_file = self.token_file_of(&provider);
        let job = self.write_job.as_mut().expect("the job was just read");
        job.answered = true;
        job.token_file = token_file;
        // The job holds the account store, not the token: the token is read at
        // send time. Spawn this job in the same step it is built, so no account
        // can change between the reviewer's confirmation and the send.
        Some(SendJob {
            generation,
            base,
            accounts: self.accounts.clone(),
            provider,
            request: exchange::WriteRequest {
                path: prepared.path,
                body: prepared.body,
                accept: prepared.accept,
            },
        })
    }

    pub(crate) fn finish_send(
        &mut self,
        generation: u64,
        outcome: Result<exchange::WriteResponse, exchange::NoAnswer>,
    ) -> bool {
        if self.slot_of(generation) != Some(Slot::Write) {
            return false;
        }
        let Some(ForgeWrite::Sending { thread }) = self.write.clone() else {
            return false;
        };
        self.touch();
        let title = self
            .write_job
            .as_ref()
            .map_or_else(|| "the service".to_owned(), |job| job.request.title.clone());
        match outcome {
            Err(exchange::NoAnswer(reason)) => {
                self.write = Some(ForgeWrite::Unknown {
                    thread,
                    why: format!(
                        "{title} did not answer ({reason}), so it is not known whether it \
                         received the reply."
                    ),
                });
                self.write_job = None;
            }
            Ok(response) if (200..300).contains(&response.status) => {
                self.learn_written(Slot::Write);
                let Some(job) = self.write_job.take() else {
                    return false;
                };
                let ForgeOperation::Reply { url, root, .. } = job.request.operation.clone() else {
                    return false;
                };
                self.generation = self.generation.wrapping_add(1).max(1);
                self.write_job = Some(Job::new(
                    ForgeRequest {
                        generation: self.generation,
                        operation: ForgeOperation::Written { url, root },
                        ..job.request
                    },
                    vec![ProviderResponse {
                        id: "written".to_owned(),
                        status: response.status,
                        authenticated: true,
                        body_use: BodyUse::Text,
                        body: response.body,
                        link: None,
                    }],
                ));
            }
            Ok(response) => {
                let why = explain_rejection(&title, &response, Write::Reply);
                self.learn_from_write(Slot::Write, &response, &why);
                self.write = Some(ForgeWrite::NotPosted { thread, why });
                self.write_job = None;
            }
        }
        true
    }

    pub(crate) fn store_comment(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        comment: ThreadComment,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Write) {
            return false;
        }
        self.touch();
        let Some(ForgeWrite::Sending { thread }) = self.write.clone() else {
            return false;
        };
        if let Some(job) = self.write_job.as_mut() {
            job.answered = true;
        }
        if let Some(ForgeThreads::Loaded(set)) = self.threads.as_mut()
            && let Some(found) = set.thread_mut(&thread)
        {
            found.push(comment.clone());
        }
        self.write = Some(ForgeWrite::Accepted {
            thread,
            comment: Some(comment),
        });
        self.reread_if_outrun();
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Write {
    Reply,
    Review,
    Act,
}

/// Whether the forge turned the account away, and not what was written. A 403
/// for asking too often is neither.
pub(super) fn rejects_the_account(response: &exchange::WriteResponse) -> bool {
    let body = response.body.as_deref().unwrap_or_default();
    match response.status {
        401 => true,
        403 => !String::from_utf8_lossy(body)
            .to_ascii_lowercase()
            .contains("rate limit"),
        _ => false,
    }
}

pub(super) fn explain_rejection(
    title: &str,
    response: &exchange::WriteResponse,
    write: Write,
) -> String {
    let said = response
        .body
        .as_deref()
        .and_then(|body| serde_json::from_slice::<serde_json::Value>(body).ok())
        .and_then(|value| value["message"].as_str().map(str::to_owned))
        .map(|message| {
            message
                .chars()
                .filter(|ch| !ch.is_control())
                .take(200)
                .collect::<String>()
        })
        .filter(|message| !message.is_empty());
    let reason = match response.status {
        401 => {
            format!("{title} did not accept the connected account (HTTP 401). Connect it again.")
        }
        403 if write == Write::Review => format!(
            "{title} does not allow the connected account to submit a review here (HTTP 403)."
        ),
        403 if write == Write::Act => {
            format!("{title} does not allow the connected account to change this (HTTP 403).")
        }
        403 => format!("{title} does not allow the connected account to reply here (HTTP 403)."),
        404 if write == Write::Review => format!(
            "{title} says the pull request no longer exists, or the account cannot see it \
             (HTTP 404)."
        ),
        404 => format!(
            "{title} says the thread or the pull request no longer exists, or the account \
             cannot see it (HTTP 404)."
        ),
        422 if write == Write::Review => {
            format!("{title} did not accept this review (HTTP 422). Nothing was published.")
        }
        422 if write == Write::Act => format!("{title} did not accept this change (HTTP 422)."),
        422 => format!("{title} did not accept this reply (HTTP 422)."),
        status => format!("{title} answered with an error (HTTP {status})."),
    };
    match said {
        Some(said) => {
            let said = said.trim_end();
            let stop = if said.ends_with(['.', '!', '?']) {
                ""
            } else {
                "."
            };
            format!("{reason} It said: {said}{stop}")
        }
        None => reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &str) -> ComponentDataValue {
        ComponentDataValue::String(value.to_owned())
    }

    fn object(fields: Vec<(&str, ComponentDataValue)>) -> ComponentDataValue {
        ComponentDataValue::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn replying_state() -> (ForgeState, u64) {
        let mut state = ForgeState::default();
        let directory = std::env::temp_dir().join(format!(
            "proofread-discussion-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        state.configure(
            AccountStore::in_data_home(Some(&directory)),
            BTreeMap::new(),
        );
        state.begin_load("dev.proofread.github");
        let token = state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(vec![
                        ForgeCapability::Open,
                        ForgeCapability::Threads,
                        ForgeCapability::Reply,
                        ForgeCapability::Revisions,
                        ForgeCapability::List,
                    ]),
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some("https://api.github.com".to_owned()),
                    ..ProviderOptions::default()
                },
            )
            .expect("declared");
        state.finish_load("dev.proofread.github");
        state
            .request_open("https://github.com/octo/proofread/pull/12")
            .expect("opens");
        (state, token)
    }

    fn prepared_for(
        request: &ForgeRequest,
        destination: &str,
        account: Option<&str>,
    ) -> PreparedWrite {
        let mut write = vec![
            ("method", string("POST")),
            ("path", string(REPLY_PATH)),
            ("body", object(vec![("body", string("Thanks!"))])),
            ("destination", string(destination)),
        ];
        if let Some(account) = account {
            write.push(("account", string(account)));
        }
        let answer = object(vec![
            ("schema", string(proofread_forge_protocol::WRITE_SCHEMA)),
            (
                "request",
                ComponentDataValue::Number(request.generation as f64),
            ),
            ("provider", string("github")),
            ("write", object(write)),
        ]);
        match translate_answer(&answer, request, &[]) {
            Ok(Answer::Prepared(write)) => write,
            other => panic!("{other:?}"),
        }
    }

    const REPLY_PATH: &str = "/repos/octo/proofread/pulls/12/comments/1001/replies";

    #[test]
    fn a_hidden_window_goes_on_with_what_is_asked_for_and_never_sends() {
        let (mut state, token) = replying_state();
        state.connect_account("github", "ghp_token").unwrap();
        let unseen = |state: &ForgeState, revisions, waiting, left_at| -> Vec<String> {
            let checks = UnseenChecks { revisions, waiting };
            let requests = state.unseen_requests("github", token, checks, left_at);
            let named = requests.iter().map(|it| match &it.operation {
                ForgeOperation::Revisions { .. } => "revisions".to_owned(),
                ForgeOperation::Waiting { .. } => "waiting".to_owned(),
                other => format!("{other:?}"),
            });
            named.collect()
        };
        let left_at = state.last_request();
        assert!(state.request_revision_check());
        let checked = state.last_request();
        assert!(state.request_waiting("github", "https://github.com/octo/proofread"));
        let thread = ThreadId::new("github", "1001");
        state.prepare_reply(&thread, "1001", "Thanks!").unwrap();

        assert!(unseen(&state, false, false, left_at).is_empty());
        assert_eq!(unseen(&state, true, false, left_at), ["revisions"]);
        assert_eq!(unseen(&state, false, true, left_at), ["waiting"]);
        assert_eq!(
            unseen(&state, false, false, checked),
            ["revisions"],
            "it had begun"
        );
        let mut all = unseen(&state, true, true, u64::MAX);
        all.sort();
        assert_eq!(all, ["revisions", "waiting"], "the reply waits");
        let other = UnseenChecks {
            revisions: true,
            waiting: true,
        };
        assert_eq!(
            state.unseen_requests("github", token + 1, other, u64::MAX),
            [],
            "a plugin that was loaded before"
        );
    }

    #[test]
    fn a_provider_cannot_make_the_host_send_anything_by_itself() {
        let (mut state, token) = replying_state();
        assert!(state.confirm_write().is_none());

        let thread = ThreadId::new("github", "1001");
        state.prepare_reply(&thread, "1001", "Thanks!").unwrap_err();
        state.connect_account("github", "ghp_token").unwrap();
        state.prepare_reply(&thread, "1001", "Thanks!").unwrap();
        assert!(
            state.confirm_write().is_none(),
            "preparing is not confirming"
        );
        let request = state.side_requests("github", token).remove(0);
        assert!(state.store_prepared(
            token,
            request.generation,
            "github",
            prepared_for(&request, "Reply in thread 1001", Some("grace"))
        ));
        assert!(matches!(state.write(), Some(ForgeWrite::Confirm(_))));
        let job = state.confirm_write().expect("the confirmed reply");
        assert_eq!(job.request.path, REPLY_PATH);
        assert_eq!(job.base, "https://api.github.com");
        assert!(
            state.confirm_write().is_none(),
            "a second confirmation sends nothing"
        );
        assert!(state.side_requests("github", token + 1).is_empty());
    }

    #[test]
    fn a_reply_prepared_for_one_account_is_never_sent_with_another() {
        let (mut state, token) = replying_state();
        let thread = ThreadId::new("github", "1001");
        state.connect_account("github", "ghp_token").unwrap();
        for replace in [true, false] {
            state.prepare_reply(&thread, "1001", "Thanks!").unwrap();
            let request = state.side_requests("github", token).remove(0);
            let write = prepared_for(&request, "Reply in thread 1001", Some("grace"));
            assert!(state.store_prepared(token, request.generation, "github", write));
            if replace {
                state.connect_account("github", "ghp_new").unwrap();
            } else {
                state.disconnect_account("github").unwrap();
            }
            assert!(state.write().is_none());
            assert!(state.confirm_write().is_none());
        }
    }

    #[test]
    fn what_the_forge_answered_decides_what_the_thread_says() {
        let (mut state, token) = replying_state();
        let thread = ThreadId::new("github", "1001");
        let confirm = |state: &mut ForgeState| {
            state.connect_account("github", "ghp_token").unwrap();
            state.prepare_reply(&thread, "1001", "Thanks!").unwrap();
            let request = state.side_requests("github", token).remove(0);
            state.store_prepared(
                token,
                request.generation,
                "github",
                prepared_for(&request, "d", None),
            );
            state.confirm_write().expect("confirmed").generation
        };
        let said = |status: u16, body: &str| exchange::WriteResponse {
            status,
            body: Some(body.as_bytes().to_vec()),
        };

        let generation = confirm(&mut state);
        assert!(state.finish_send(
            generation,
            Ok(said(403, r#"{"message":"Forbidden thing"}"#))
        ));
        let Some(ForgeWrite::NotPosted { why, .. }) = state.write().cloned() else {
            panic!("{:?}", state.write());
        };
        assert!(
            why.contains("does not allow") && why.contains("Forbidden thing"),
            "{why}"
        );
        state.cancel_write();

        let generation = confirm(&mut state);
        assert!(state.finish_send(generation, Err(exchange::NoAnswer("timed out".into()))));
        let Some(ForgeWrite::Unknown { why, .. }) = state.write().cloned() else {
            panic!("{:?}", state.write());
        };
        assert!(why.contains("not known whether"), "{why}");
        state.cancel_write();

        let old = confirm(&mut state);
        state
            .request_open("https://github.com/octo/proofread/pull/13")
            .unwrap();
        assert!(
            !state.finish_send(old, Ok(said(201, "{}"))),
            "an answer nobody waits for changes nothing"
        );
        assert!(state.write().is_none());
    }
}
