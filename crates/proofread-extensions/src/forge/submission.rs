//! Submitting a review: the reviewer's selected findings, a summary and a
//! verdict, sent to the forge as one review.
//!
//! This is the third operation that writes, and it rides on the same contract
//! as a reply: the provider never reaches the network and never sees an account
//! token, it only *describes* one write, and nothing leaves the host until the
//! reviewer confirms. What differs is what the host knows about the content.
//!
//! - The host gives the provider only the findings the reviewer selected for
//!   this destination (never the rest of the draft), the summary, the verdict
//!   and the revisions the review is pinned to (`submit`, JSON text).
//! - The provider answers with `proofread.forge-write/1`, whose `write.body`
//!   is a **review request**: `{commit_id, event, body?, comments?}`, with
//!   `event` one of `COMMENT`, `APPROVE`, `REQUEST_CHANGES` and each comment
//!   `{path, line, side, body}` with `side` `LEFT` (the original side) or
//!   `RIGHT` (the modified side). The shape is the contract's own, so the host
//!   can read back exactly what would be sent.
//! - The host validates that prepared review against the submission it asked
//!   for (in `proofread-forge-protocol`, as the write is read), and refuses it
//!   unless: the commit is the pinned head; the event is the
//!   verdict; every selected line finding is one comment, at its path, line and
//!   side, with its words unchanged, and no other comment exists; the review
//!   body carries the summary, every comparison finding and every file finding
//!   (naming its path) unchanged; and nothing else is in the request.
//! - The preview the reviewer reads is built from that validated review request
//!   itself, not from a second description, so what is read is what is sent.
//! - Before the confirmation is offered, and again when the reviewer confirms,
//!   the host has the provider say where the review is now (`revisions`). If
//!   the base or head is not the one the review is pinned to, the submission is
//!   paused: nothing is sent.
//! - After the forge accepts the review, the provider is handed its answer
//!   (`submitted`) and says which review was created
//!   (`proofread.forge-submitted/1`: `{submitted: {id, url?}}`).
//!
//! A write body is bounded at
//! [`MAX_SUBMISSION_WRITE_BYTES`](proofread_forge_protocol::MAX_SUBMISSION_WRITE_BYTES)
//! encoded bytes: the
//! reviewer's own words are bounded at 256 KiB across at most 100 findings, and
//! the rest is paths and JSON escaping.

use std::time::{SystemTime, UNIX_EPOCH};

use proofread_forge_protocol::{CreatedReview, ReviewWrite, WrittenComment};
use proofread_review::{FindingId, Submission, SubmittedPlace, Verdict};

use super::discussion::{Job, PreparedWrite, SendJob, Slot, Write, explain_rejection};
use super::*;

/// The operation the provider receives, as the JSON the plugin parses.
pub(super) fn operation_json(url: &str, submission: &Submission) -> serde_json::Value {
    use serde_json::json;
    let findings: Vec<serde_json::Value> = submission
        .findings()
        .iter()
        .map(|found| match found.place() {
            SubmittedPlace::Comparison => {
                json!({"id": found.id().as_str(), "kind": "comparison", "text": found.text()})
            }
            SubmittedPlace::File { path } => json!({
                "id": found.id().as_str(),
                "kind": "file",
                "path": path,
                "text": found.text(),
            }),
            SubmittedPlace::Line {
                path, side, line, ..
            } => json!({
                "id": found.id().as_str(),
                "kind": "line",
                "path": path,
                "side": side.token(),
                "line": line,
                "text": found.text(),
            }),
        })
        .collect();
    json!({
        "kind": "submit",
        "url": url,
        "base": submission.base(),
        "head": submission.head(),
        "verdict": submission.verdict().token(),
        "summary": submission.summary(),
        "findings": findings,
    })
}

/// A review the provider prepared, validated, and waiting for the reviewer.
///
/// Every part of it is read from the request that would be sent, so the
/// preview and the request cannot disagree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedSubmission {
    submission: Submission,
    review: ReviewWrite,
    destination: String,
    account: Option<String>,
    api: String,
    path: String,
    body: String,
    accept: Option<String>,
    title: String,
}

impl PreparedSubmission {
    /// What the reviewer asked to send: the selected findings, in full.
    pub fn submission(&self) -> &Submission {
        &self.submission
    }

    /// The commit the comments are attached to: the full head id.
    pub fn commit_id(&self) -> &str {
        self.review.commit_id()
    }

    /// The base revision the review is pinned to.
    pub fn base(&self) -> &str {
        self.submission.base()
    }

    /// The verdict, as the request carries it.
    pub fn verdict(&self) -> Verdict {
        self.review.verdict()
    }

    /// The review's body exactly as it is sent: the summary and the findings
    /// that are not comments on a line. Empty when the request has none.
    pub fn body(&self) -> &str {
        self.review.body()
    }

    /// The inline comments exactly as they are sent.
    pub fn comments(&self) -> &[WrittenComment] {
        self.review.comments()
    }

    /// Where the provider says it goes, in its own words.
    pub fn destination(&self) -> &str {
        &self.destination
    }

    /// The account the provider says the review will be posted as.
    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    /// The API address the request goes to, as the host resolved it.
    pub fn api(&self) -> &str {
        &self.api
    }

    /// The path of the one request that will be made.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The JSON text of the one request that will be made.
    pub fn request_body(&self) -> &str {
        &self.body
    }

    /// The title of the provider that prepared it.
    pub fn provider_title(&self) -> &str {
        &self.title
    }
}

/// A submission attempt that is about to leave the host: what the application
/// must make durable *before* the request is made. The application keeps it as
/// its submission attempt record, which also says what became of it.
///
/// If the application ends while the forge holds the answer, this is all that
/// is known afterwards, which is why it is written first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionAttempt {
    provider: String,
    address: String,
    prepared: PreparedSubmission,
}

impl SubmissionAttempt {
    /// The provider the review is sent through.
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// The address of the pull request it is sent to.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Everything that is about to be sent.
    pub fn prepared(&self) -> &PreparedSubmission {
        &self.prepared
    }
}

/// One finding as it was sent: its identity and exact words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentFinding {
    id: FindingId,
    text: String,
    place: SubmittedPlace,
}

impl SentFinding {
    /// The private finding it is the copy of.
    pub fn id(&self) -> &FindingId {
        &self.id
    }

    /// The exact words that were sent.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where they were sent.
    pub fn place(&self) -> &SubmittedPlace {
        &self.place
    }
}

/// A review the forge accepted, in a form that can be kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentReview {
    review_id: Option<String>,
    url: Option<String>,
    commit_id: String,
    base: String,
    verdict: Verdict,
    sent_at: u64,
    summary: String,
    body: String,
    destination: String,
    account: Option<String>,
    findings: Vec<SentFinding>,
}

impl SentReview {
    fn new(prepared: &PreparedSubmission, created: Option<CreatedReview>) -> Self {
        let (review_id, url) = match created {
            Some(created) => (
                Some(created.id().to_owned()),
                created.url().map(str::to_owned),
            ),
            None => (None, None),
        };
        Self {
            review_id,
            url,
            commit_id: prepared.review.commit_id().to_owned(),
            base: prepared.submission.base().to_owned(),
            verdict: prepared.review.verdict(),
            sent_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs()),
            summary: prepared.submission.summary().to_owned(),
            body: prepared.review.body().to_owned(),
            destination: prepared.destination.clone(),
            account: prepared.account.clone(),
            findings: prepared
                .submission
                .findings()
                .iter()
                .map(|found| SentFinding {
                    id: found.id().clone(),
                    text: found.text().to_owned(),
                    place: found.place().clone(),
                })
                .collect(),
        }
    }

    /// The forge's identity for the review, when it said one.
    pub fn review_id(&self) -> Option<&str> {
        self.review_id.as_deref()
    }

    /// The review's address, when the forge gave one.
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }

    /// The commit the comments were attached to.
    pub fn commit_id(&self) -> &str {
        &self.commit_id
    }

    /// The base revision the review was pinned to.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The verdict that was sent.
    pub fn verdict(&self) -> Verdict {
        self.verdict
    }

    /// When the forge accepted it, in seconds since the Unix epoch on this
    /// device's clock.
    pub fn sent_at(&self) -> u64 {
        self.sent_at
    }

    /// The summary that was sent, trimmed; empty when there was none.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// The review's body as it was sent.
    pub fn body(&self) -> &str {
        &self.body
    }

    /// Where it was sent, in the provider's words.
    pub fn destination(&self) -> &str {
        &self.destination
    }

    /// The account it was sent as, when the provider said which.
    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    /// The findings that were sent, with the exact words of each.
    pub fn findings(&self) -> &[SentFinding] {
        &self.findings
    }
}

/// Where the opened review is now, when that is not where it is pinned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewMoved {
    pinned: (String, String),
    now: (String, String),
    before_send: bool,
}

impl ReviewMoved {
    /// The base and head the review is pinned to.
    pub fn pinned(&self) -> (&str, &str) {
        (&self.pinned.0, &self.pinned.1)
    }

    /// The base and head the pull request has now.
    pub fn now(&self) -> (&str, &str) {
        (&self.now.0, &self.now.1)
    }

    /// Whether it was found out when the reviewer confirmed, rather than when
    /// the submission was first prepared.
    pub fn found_when_confirming(&self) -> bool {
        self.before_send
    }
}

/// Where a submission stands, from preparing it to knowing what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeSubmission {
    /// Reading where the pull request is now. Nothing has been sent.
    Checking { before_send: bool },
    /// The provider is preparing the review. Nothing has been sent.
    Preparing,
    /// Prepared and waiting for the reviewer: nothing has been sent.
    Confirm(Box<PreparedSubmission>),
    /// Confirmed; the request is on its way.
    Sending,
    /// The pull request is not where the review is pinned. Nothing was sent.
    Paused(ReviewMoved),
    /// The head could not be checked or the provider could not prepare the
    /// review, so nothing was or will be sent.
    Failed(ForgeFailure),
    /// The forge accepted the review.
    Accepted(Box<SentReview>),
    /// The forge answered and did not accept it. Nothing was published.
    NotSubmitted { why: String },
    /// There was no answer: whether the forge received it is not known.
    Unknown { why: String },
}

/// Why the host refuses to start a submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmitRefusal {
    /// A review is posted as an account, and none is connected.
    AccountRequired,
    /// The provider cannot take this review, or there is nothing to send it to.
    Unavailable(String),
}

/// Everything a submission owns inside the forge state.
#[derive(Default)]
pub(super) struct SubmitState {
    pub(super) state: Option<ForgeSubmission>,
    pub(super) job: Option<Job>,
    /// What was asked for, kept across the checks before and after preparing.
    pub(super) input: Option<Submission>,
    /// The review waiting for confirmation, or being sent.
    pub(super) prepared: Option<PreparedSubmission>,
    /// The request the host must now make, once.
    pub(super) send: Option<SendJob>,
    /// The reviewer confirmed this review. Leaving the review cancels a check
    /// before sending, but not a write that has already been posted.
    pub(super) confirmed: bool,
    /// The provider and address this review was prepared for. A read of another
    /// review afterwards does not move where it is sent or recorded.
    pub(super) address: Option<(String, String)>,
    /// The plugin whose provider prepared this review is no longer loaded. The
    /// request that already left is still waited for; what cannot happen any
    /// more is asking that provider which review was created. A replacement
    /// load must not answer for an attempt it never made.
    pub(super) provider_left: bool,
}

impl ForgeState {
    /// Where the submission stands.
    pub(crate) fn submission(&self) -> Option<&ForgeSubmission> {
        self.submit.state.as_ref()
    }

    /// The provider and address the submission in flight belongs to: the
    /// review it was prepared for, whichever review is on screen now.
    pub(crate) fn submission_address(&self) -> Option<(String, String)> {
        self.submit.address.clone()
    }

    /// Drops any submission, and what it was preparing or had prepared.
    pub(super) fn forget_submission(&mut self) {
        self.submit = SubmitState::default();
        self.touch();
    }

    /// The verdicts the opened review's provider supports, or why it takes no
    /// review at all.
    pub(crate) fn submit_support(&self) -> Result<Vec<Verdict>, String> {
        let Some((provider, _)) = self.opened_url() else {
            return Err("There is no opened pull request to submit a review to.".to_owned());
        };
        let Some(declared) = self.provider(&provider) else {
            return Err("The provider is not loaded.".to_owned());
        };
        if !declared.supports(ForgeCapability::Submit) {
            return Err(format!(
                "{} does not take reviews from Proofread, so there is no way to submit this one \
                 from here.",
                declared.title
            ));
        }
        if !declared.supports(ForgeCapability::Revisions) {
            return Err(format!(
                "{} cannot say where the pull request is now, so Proofread cannot check its head \
                 before sending and does not submit a review to it.",
                declared.title
            ));
        }
        Ok(declared.verdicts().to_vec())
    }

    /// Starts preparing the review `submission` describes.
    ///
    /// The first step is to read where the pull request is now; only if it is
    /// still where the review is pinned does the provider prepare anything.
    /// Nothing is sent.
    pub(crate) fn prepare_submission(
        &mut self,
        submission: Submission,
    ) -> Result<(), SubmitRefusal> {
        let verdicts = self.submit_support().map_err(SubmitRefusal::Unavailable)?;
        let (provider, url) = self.opened_url().expect("support needs an opened review");
        let declared = self.provider(&provider).expect("support needs a provider");
        if !verdicts.contains(&submission.verdict()) {
            return Err(SubmitRefusal::Unavailable(format!(
                "{} does not support the verdict {}.",
                declared.title,
                submission.verdict().words()
            )));
        }
        if !self.account_connected(&provider) {
            return Err(SubmitRefusal::AccountRequired);
        }
        if matches!(
            self.submit.state,
            Some(
                ForgeSubmission::Checking { .. }
                    | ForgeSubmission::Preparing
                    | ForgeSubmission::Sending
            )
        ) {
            return Err(SubmitRefusal::Unavailable(
                "A review is already being prepared or sent.".to_owned(),
            ));
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.submit = SubmitState {
            state: Some(ForgeSubmission::Checking { before_send: false }),
            job: Some(Job::new(
                ForgeRequest {
                    generation: self.generation,
                    plugin,
                    provider: provider.clone(),
                    title,
                    operation: ForgeOperation::Revisions { url: url.clone() },
                },
                Vec::new(),
            )),
            input: Some(submission),
            prepared: None,
            send: None,
            confirmed: false,
            address: Some((provider, url)),
            provider_left: false,
        };
        self.touch();
        Ok(())
    }

    /// Whether a review the reviewer confirmed has actually been posted: the
    /// write itself is out, and its answer may come whichever review is opened
    /// next. Nothing earlier — the check before sending, or a preparation — has
    /// sent anything, so it can be let go.
    pub(super) fn posted(&self) -> bool {
        self.submit.confirmed && matches!(self.submit.state, Some(ForgeSubmission::Sending))
    }

    /// Lets go of the submission.
    ///
    /// A review already posted is not recalled: its answer still settles in its
    /// original history. Anything before the post has sent nothing, so it is
    /// forgotten; otherwise a provider that stopped answering the check before
    /// sending would hold the host for good, and no review could be prepared
    /// again.
    pub(crate) fn cancel_submission(&mut self) {
        if !self.posted() {
            self.forget_submission();
        }
    }

    /// The plugin whose provider prepared the review being submitted is being
    /// unloaded.
    ///
    /// A request that already left is still waited for: its answer decides what
    /// became of the review. What cannot happen any more is asking that provider
    /// which review it created, so an accepted send settles without that, the
    /// same as when reading it back fails after the answer. A replacement load
    /// then has no job of this attempt to answer for.
    pub(super) fn forget_submission_provider(&mut self) {
        if !self.posted() {
            return;
        }
        self.submit.provider_left = true;
        let reading_back =
            self.submit.job.as_ref().is_some_and(|job| {
                matches!(job.request.operation, ForgeOperation::Submitted { .. })
            });
        if !reading_back {
            return;
        }
        let Some(prepared) = self.submit.prepared.clone() else {
            return;
        };
        self.submit.job = None;
        self.submit.state = Some(ForgeSubmission::Accepted(Box::new(SentReview::new(
            &prepared, None,
        ))));
        self.touch();
    }

    /// The reviewer confirmed: read where the pull request is now once more,
    /// and send the prepared review only if it has not moved.
    ///
    /// Only a review waiting for confirmation can be confirmed, and doing so
    /// moves it on, so a second confirmation finds nothing to send.
    pub(crate) fn confirm_submission(&mut self) -> bool {
        let Some(ForgeSubmission::Confirm(_)) = self.submit.state else {
            return false;
        };
        let Some((provider, url)) = self.opened_url() else {
            return false;
        };
        let Some(declared) = self.provider(&provider) else {
            return false;
        };
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.submit.confirmed = true;
        self.submit.state = Some(ForgeSubmission::Checking { before_send: true });
        self.submit.job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Revisions { url },
            },
            Vec::new(),
        ));
        self.touch();
        true
    }

    /// The request the host must make now, taken once.
    pub(crate) fn take_pending_send(&mut self) -> Option<SendJob> {
        self.submit.send.take()
    }

    /// The review being sent, as the application must record it first.
    pub(crate) fn sending_attempt(&self) -> Option<SubmissionAttempt> {
        if !matches!(self.submit.state, Some(ForgeSubmission::Sending)) {
            return None;
        }
        let (provider, address) = self.submit.address.clone()?;
        Some(SubmissionAttempt {
            provider,
            address,
            prepared: self.submit.prepared.clone()?,
        })
    }

    /// The application could not make the attempt durable, so the review is not
    /// sent: nothing left, and nothing is published.
    pub(crate) fn refuse_send(&mut self, generation: u64, why: String) -> bool {
        if self.slot_of(generation) != Some(Slot::Submit)
            || !matches!(self.submit.state, Some(ForgeSubmission::Sending))
        {
            return false;
        }
        self.touch();
        self.submit.state = Some(ForgeSubmission::NotSubmitted { why });
        self.submit.job = None;
        true
    }

    /// Takes where the pull request is now, for a submission that asked.
    pub(super) fn submit_checked(&mut self, latest: ForgeRevisions) {
        let Some(ForgeSubmission::Checking { before_send }) = self.submit.state else {
            return;
        };
        let Some(input) = self.submit.input.clone() else {
            return;
        };
        self.touch();
        if let Some(job) = self.submit.job.as_mut() {
            job.answered = true;
        }
        if latest.base().1 != input.base() || latest.head().1 != input.head() {
            self.submit.state = Some(ForgeSubmission::Paused(ReviewMoved {
                pinned: (input.base().to_owned(), input.head().to_owned()),
                now: (latest.base().1.to_owned(), latest.head().1.to_owned()),
                before_send,
            }));
            self.submit.job = None;
            self.submit.prepared = None;
            return;
        }
        let Some(job) = self.submit.job.as_ref() else {
            return;
        };
        let request = job.request.clone();
        if !before_send {
            let ForgeOperation::Revisions { url } = request.operation.clone() else {
                return;
            };
            self.generation = self.generation.wrapping_add(1).max(1);
            self.submit.state = Some(ForgeSubmission::Preparing);
            self.submit.job = Some(Job::new(
                ForgeRequest {
                    generation: self.generation,
                    operation: ForgeOperation::Submit {
                        url,
                        submission: input,
                    },
                    ..request
                },
                Vec::new(),
            ));
            return;
        }
        // Unchanged: the confirmed review is sent, once.
        let Some(prepared) = self.submit.prepared.clone() else {
            return;
        };
        let Some(base) = self.api_base(&request.provider) else {
            self.submit.state = Some(ForgeSubmission::Failed(ForgeFailure::new(
                ForgeFailureKind::Other,
                "The provider declared no API address for the host to use. Nothing was sent.",
            )));
            self.submit.job = None;
            return;
        };
        self.submit.state = Some(ForgeSubmission::Sending);
        // The job holds the account store, not the token: the token is read at
        // send time. Spawn this job in the same step it is built, so no account
        // can change between the reviewer's confirmation and the send.
        self.submit.send = Some(SendJob {
            generation: request.generation,
            base,
            accounts: self.accounts.clone(),
            provider: request.provider.clone(),
            request: exchange::WriteRequest {
                path: prepared.path.clone(),
                body: prepared.body.clone(),
                accept: prepared.accept.clone(),
            },
        });
    }

    /// Stores the review a provider prepared, ready for the reviewer.
    pub(super) fn store_prepared_submission(&mut self, prepared: PreparedWrite) -> bool {
        let Some(ForgeSubmission::Preparing) = self.submit.state else {
            return false;
        };
        let Some(input) = self.submit.input.clone() else {
            return false;
        };
        let Some(job) = self.submit.job.as_mut() else {
            return false;
        };
        let ForgeOperation::Submit { .. } = job.request.operation else {
            return false;
        };
        let Some(review) = prepared.review().cloned() else {
            return false;
        };
        let provider = job.request.provider.clone();
        let title = job.request.title.clone();
        job.answered = true;
        let api = self.api_base(&provider).unwrap_or_default();
        let prepared = PreparedSubmission {
            submission: input,
            review,
            destination: prepared.destination().to_owned(),
            account: prepared.account().map(str::to_owned),
            api,
            path: prepared.path().to_owned(),
            body: prepared.body().to_string(),
            accept: prepared.accept().map(str::to_owned),
            title,
        };
        self.submit.prepared = Some(prepared.clone());
        self.submit.state = Some(ForgeSubmission::Confirm(Box::new(prepared)));
        self.touch();
        true
    }

    /// Takes what the forge answered to the confirmed review.
    pub(crate) fn finish_submit_send(
        &mut self,
        generation: u64,
        outcome: Result<exchange::WriteResponse, exchange::NoAnswer>,
    ) -> bool {
        if self.slot_of(generation) != Some(Slot::Submit)
            || !matches!(self.submit.state, Some(ForgeSubmission::Sending))
        {
            return false;
        }
        self.touch();
        let title = self
            .submit
            .job
            .as_ref()
            .map_or_else(|| "the service".to_owned(), |job| job.request.title.clone());
        match outcome {
            Err(exchange::NoAnswer(reason)) => {
                self.submit.state = Some(ForgeSubmission::Unknown {
                    why: format!(
                        "{title} did not answer ({reason}), so it is not known whether it \
                         received the review."
                    ),
                });
                self.submit.job = None;
            }
            Ok(response) if (200..300).contains(&response.status) => {
                // The forge accepted it, so accepted it is: whether or not the
                // provider that prepared it is still loaded to say which review
                // it made, the send itself is not in doubt.
                let Some(prepared) = self.submit.prepared.clone() else {
                    // Sending always follows preparing; with nothing prepared
                    // there is nothing to report the send as.
                    return true;
                };
                let reading_back = !self.submit.provider_left
                    && self.submit.job.as_ref().is_some_and(|job| {
                        matches!(job.request.operation, ForgeOperation::Revisions { .. })
                            && self.provider(&job.request.provider).is_some()
                    });
                let Some(job) = self.submit.job.take().filter(|_| reading_back) else {
                    // No one can say which review was created any more, or the
                    // provider never could: accept it without that answer, as a
                    // failed read-back already does.
                    self.submit.state = Some(ForgeSubmission::Accepted(Box::new(SentReview::new(
                        &prepared, None,
                    ))));
                    return true;
                };
                let ForgeOperation::Revisions { url } = job.request.operation.clone() else {
                    return false;
                };
                // Hand the answer back to the provider so it can say which
                // review was created. The review is already sent: whatever
                // comes of this, it is reported as accepted.
                self.generation = self.generation.wrapping_add(1).max(1);
                self.submit.job = Some(Job::new(
                    ForgeRequest {
                        generation: self.generation,
                        operation: ForgeOperation::Submitted { url },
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
                self.submit.state = Some(ForgeSubmission::NotSubmitted {
                    why: explain_rejection(&title, &response, Write::Review),
                });
                self.submit.job = None;
            }
        }
        true
    }

    /// Stores which review the forge created from the accepted submission.
    pub(crate) fn store_submitted(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        created: CreatedReview,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Submit)
            || !matches!(self.submit.state, Some(ForgeSubmission::Sending))
        {
            return false;
        }
        let Some(prepared) = self.submit.prepared.clone() else {
            return false;
        };
        if let Some(job) = self.submit.job.as_mut() {
            job.answered = true;
        }
        self.submit.state = Some(ForgeSubmission::Accepted(Box::new(SentReview::new(
            &prepared,
            Some(created),
        ))));
        self.touch();
        true
    }

    /// Ends a submission's request with a failure.
    pub(super) fn fail_submission(&mut self, failure: ForgeFailure) {
        self.touch();
        let reading_back =
            self.submit.job.as_ref().is_some_and(|job| {
                matches!(job.request.operation, ForgeOperation::Submitted { .. })
            });
        match self.submit.state {
            Some(ForgeSubmission::Sending) if reading_back => {
                // The review went out; only reading back which one was created
                // failed.
                if let Some(prepared) = self.submit.prepared.clone() {
                    self.submit.state = Some(ForgeSubmission::Accepted(Box::new(SentReview::new(
                        &prepared, None,
                    ))));
                }
                self.submit.job = None;
            }
            Some(ForgeSubmission::Checking { .. } | ForgeSubmission::Preparing) => {
                self.submit.state = Some(ForgeSubmission::Failed(failure));
                self.submit.job = None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::Side;
    use proofread_forge_protocol::SUBMITTED_SCHEMA;
    use proofread_forge_transport::accounts::AccountStore;
    use proofread_review::{
        ChangedFile, Comparison, ComparisonContext, ComparisonId, Content, Destination, FileId,
        FileSide, FindingTarget, ReviewDraft, ReviewId, ReviewSourceId, Snapshot, SnapshotId,
    };
    use std::collections::BTreeMap;

    const BASE: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
    const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
    const NEWER: &str = "1234567890abcdef1234567890abcdef12345678";
    const PATH: &str = "/repos/octo/proofread/pulls/12/reviews";
    const URL: &str = "https://github.com/octo/proofread/pull/12";

    /// A comparison whose file has a line 2 on each side.
    fn comparison() -> Comparison {
        Comparison::new(
            ComparisonId::new("c"),
            Snapshot::new(SnapshotId::new("o"), "base"),
            Snapshot::new(SnapshotId::new("m"), "head"),
            [ChangedFile::new(
                FileId::new("src/lib.rs"),
                FileSide::present("src/lib.rs", Content::text("one\ntwo\n")),
                FileSide::present("src/lib.rs", Content::text("one\nTWO\nthree\n")),
            )],
        )
    }

    /// Two findings of each kind, so a test can select one and see only it.
    fn draft() -> (ReviewDraft, Vec<FindingId>) {
        let comparison = comparison();
        let against = ComparisonContext::new(&comparison, BASE, HEAD);
        let file = FileId::new("src/lib.rs");
        let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        let ids = vec![
            draft
                .add(
                    "On the whole: split this.",
                    against.clone(),
                    FindingTarget::Comparison,
                )
                .unwrap(),
            draft
                .add(
                    "This file needs a header.",
                    against.clone(),
                    FindingTarget::file(&comparison, &file).unwrap(),
                )
                .unwrap(),
            draft
                .add(
                    "Why TWO here?",
                    against.clone(),
                    FindingTarget::line(&comparison, &file, Side::Modified, 2).unwrap(),
                )
                .unwrap(),
            draft
                .add(
                    "Was this two before?",
                    against,
                    FindingTarget::line(&comparison, &file, Side::Original, 2).unwrap(),
                )
                .unwrap(),
        ];
        (draft, ids)
    }

    fn submission(select: &[usize], verdict: Verdict, summary: &str) -> Submission {
        let (mut draft, ids) = draft();
        for (index, id) in ids.iter().enumerate() {
            if !select.contains(&index) {
                draft.leave_out(Destination::Forge, id).unwrap();
            }
        }
        draft.set_summary(Destination::Forge, summary).unwrap();
        Submission::of_draft(
            &draft,
            Destination::Forge,
            &proofread_review::Delivered::none(),
            verdict,
            BASE,
            HEAD,
        )
        .unwrap()
    }

    fn request(submission: Submission) -> ForgeRequest {
        ForgeRequest {
            generation: 9,
            plugin: "dev.proofread.github".to_owned(),
            provider: "github".to_owned(),
            title: "GitHub".to_owned(),
            operation: ForgeOperation::Submit {
                url: URL.to_owned(),
                submission,
            },
        }
    }

    fn data(value: &serde_json::Value) -> ComponentDataValue {
        match value {
            serde_json::Value::Null => ComponentDataValue::Null,
            serde_json::Value::Bool(flag) => ComponentDataValue::Boolean(*flag),
            serde_json::Value::Number(number) => {
                ComponentDataValue::Number(number.as_f64().unwrap())
            }
            serde_json::Value::String(text) => ComponentDataValue::String(text.clone()),
            serde_json::Value::Array(items) => {
                ComponentDataValue::Array(items.iter().map(data).collect())
            }
            serde_json::Value::Object(fields) => ComponentDataValue::Object(
                fields
                    .iter()
                    .map(|(name, value)| (name.clone(), data(value)))
                    .collect(),
            ),
        }
    }

    fn written(body: serde_json::Value) -> ComponentDataValue {
        data(&serde_json::json!({
            "schema": "proofread.forge-write/1",
            "request": 9,
            "provider": "github",
            "write": {
                "method": "POST",
                "path": PATH,
                "body": body,
                "destination": "Review on octo/proofread#12 on GitHub",
                "account": "grace",
            },
        }))
    }

    fn prepared(
        select: &[usize],
        verdict: Verdict,
        summary: &str,
    ) -> Result<PreparedWrite, String> {
        let request = request(submission(select, verdict, summary));
        let body = good_body(select, verdict, summary);
        match super::translate_answer(&written(body), &request, &[])? {
            Answer::Prepared(write) => Ok(write),
            other => panic!("{other:?}"),
        }
    }

    /// The review request a faithful provider prepares for the selection.
    fn good_body(select: &[usize], verdict: Verdict, summary: &str) -> serde_json::Value {
        let submission = submission(select, verdict, summary);
        let mut parts: Vec<String> = Vec::new();
        if !submission.summary().is_empty() {
            parts.push(submission.summary().to_owned());
        }
        let mut comments = Vec::new();
        for found in submission.findings() {
            match found.place() {
                SubmittedPlace::Comparison => parts.push(found.text().to_owned()),
                SubmittedPlace::File { path } => {
                    parts.push(format!("On the file `{path}`:\n{}", found.text()));
                }
                SubmittedPlace::Line {
                    path, side, line, ..
                } => comments.push(serde_json::json!({
                    "path": path,
                    "line": line,
                    "side": if *side == Side::Original { "LEFT" } else { "RIGHT" },
                    "body": found.text(),
                })),
            }
        }
        let mut body = serde_json::json!({
            "commit_id": HEAD,
            "event": match verdict {
                Verdict::Comment => "COMMENT",
                Verdict::Approve => "APPROVE",
                Verdict::RequestChanges => "REQUEST_CHANGES",
            },
        });
        if !parts.is_empty() {
            body["body"] = parts.join("\n\n").into();
        }
        if !comments.is_empty() {
            body["comments"] = comments.into();
        }
        body
    }

    #[test]
    fn an_unselected_finding_cannot_be_in_the_request_because_the_operation_never_had_it() {
        // Only the selected finding crosses to the provider.
        let operation = operation_json(URL, &submission(&[2], Verdict::Comment, ""));
        let text = operation.to_string();
        assert!(text.contains("Why TWO here?"));
        for unselected in ["Was this two before?", "split this", "needs a header"] {
            assert!(!text.contains(unselected), "{text}");
        }
        assert_eq!(operation["head"], HEAD);
        assert_eq!(operation["verdict"], "comment");
        assert_eq!(operation["findings"][0]["side"], "modified");
    }

    /// A state that opened the pull request with a provider that submits.
    fn submitting_state(operations: Vec<ForgeCapability>) -> ForgeState {
        let mut state = ForgeState::default();
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "proofread-submission-state-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        state.configure(
            AccountStore::in_data_home(Some(&directory)),
            BTreeMap::new(),
        );
        state.begin_load("dev.proofread.github");
        state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(operations),
                    verdicts: vec![Verdict::Comment, Verdict::Approve],
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some("https://api.github.com".to_owned()),
                    source: None,
                },
            )
            .expect("declared");
        state.finish_load("dev.proofread.github");
        state.request_open(URL).expect("opens");
        state
    }

    fn all_operations() -> Vec<ForgeCapability> {
        vec![
            ForgeCapability::Open,
            ForgeCapability::Revisions,
            ForgeCapability::Submit,
        ]
    }

    fn moved(base: &str, head: &str) -> ForgeRevisions {
        use proofread_forge_protocol::{Operation, Request, Value, translate_revisions};
        let side = |name: &str, id: &str| {
            Value::Object(vec![
                ("name".to_owned(), Value::String(name.to_owned())),
                ("id".to_owned(), Value::String(id.to_owned())),
            ])
        };
        let answer = Value::Object(vec![
            (
                "schema".to_owned(),
                Value::String(proofread_forge_protocol::REVISIONS_SCHEMA.to_owned()),
            ),
            ("request".to_owned(), Value::Number(7.)),
            ("provider".to_owned(), Value::String("github".to_owned())),
            ("base".to_owned(), side("main", base)),
            ("head".to_owned(), side("topic", head)),
        ]);
        let request = Request {
            generation: 7,
            provider: "github",
            operation: Operation::Other,
        };
        translate_revisions(&answer, &request).expect("a valid revisions answer")
    }

    fn current(state: &ForgeState) -> u64 {
        state.submit.job.as_ref().expect("a job").request.generation
    }

    fn rejected(status: u16, message: &str) -> exchange::WriteResponse {
        exchange::WriteResponse {
            status,
            body: Some(format!("{{\"message\":\"{message}\"}}").into_bytes()),
        }
    }

    #[test]
    fn a_provider_that_does_not_submit_says_so_and_nothing_is_asked_of_it() {
        let mut state = submitting_state(vec![ForgeCapability::Open, ForgeCapability::Revisions]);
        state.connect_account("github", "ghp_token").unwrap();
        let why = state.submit_support().unwrap_err();
        assert!(why.contains("does not take reviews"), "{why}");
        let refusal = state.prepare_submission(submission(&[], Verdict::Approve, ""));
        assert!(matches!(refusal, Err(SubmitRefusal::Unavailable(_))));
        assert!(state.submission().is_none());

        // A provider that cannot say where the pull request is now cannot have
        // its head rechecked, so it is not offered either.
        let mut blind = submitting_state(vec![ForgeCapability::Open, ForgeCapability::Submit]);
        assert!(
            blind
                .submit_support()
                .unwrap_err()
                .contains("where the pull request is now")
        );
        assert!(
            blind
                .prepare_submission(submission(&[], Verdict::Approve, ""))
                .is_err()
        );

        // A verdict the provider did not declare is refused.
        let mut some = submitting_state(all_operations());
        some.connect_account("github", "ghp_token").unwrap();
        assert!(matches!(
            some.prepare_submission(submission(&[], Verdict::RequestChanges, "Because.")),
            Err(SubmitRefusal::Unavailable(_))
        ));
        // And a review is posted as an account.
        let mut anonymous = submitting_state(all_operations());
        assert_eq!(
            anonymous.prepare_submission(submission(&[], Verdict::Approve, "")),
            Err(SubmitRefusal::AccountRequired)
        );
    }

    #[test]
    fn a_review_is_checked_prepared_confirmed_rechecked_and_sent_once() {
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        let session = state.session_of("github");
        state
            .prepare_submission(submission(&[2], Verdict::Comment, "Mind this."))
            .unwrap();
        assert_eq!(
            state.submission(),
            Some(&ForgeSubmission::Checking { before_send: false })
        );
        assert!(
            !state.confirm_submission() && state.take_pending_send().is_none(),
            "nothing is confirmed before it is prepared"
        );

        // The head is read first; unchanged, the provider is asked to prepare.
        let asked = state.side_requests("github", session).remove(0);
        assert!(matches!(asked.operation, ForgeOperation::Revisions { .. }));
        assert!(state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD)));
        assert_eq!(state.submission(), Some(&ForgeSubmission::Preparing));
        let asked = state.side_requests("github", session).remove(0);
        assert!(matches!(asked.operation, ForgeOperation::Submit { .. }));
        let write = prepared(&[2], Verdict::Comment, "Mind this.").unwrap();
        // A stale generation cannot answer for it.
        assert!(!state.store_prepared(session, asked.generation + 1, "github", write.clone()));
        assert!(state.store_prepared(session, asked.generation, "github", write));
        assert!(matches!(
            state.submission(),
            Some(ForgeSubmission::Confirm(_))
        ));
        assert!(
            state.take_pending_send().is_none(),
            "a prepared review is not a sent one"
        );

        // Confirming reads the head again before anything is sent.
        assert!(state.confirm_submission());
        assert!(
            !state.confirm_submission(),
            "a second confirmation finds nothing to confirm"
        );
        assert!(
            state.take_pending_send().is_none(),
            "not before the recheck"
        );
        let asked = state.side_requests("github", session).remove(0);
        assert!(state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD)));
        assert_eq!(state.submission(), Some(&ForgeSubmission::Sending));
        let send = state.take_pending_send().expect("sent now");
        // What the application must make durable first is the whole review,
        // with where it goes.
        let attempt = state.sending_attempt().expect("an attempt is being sent");
        assert_eq!(attempt.provider(), "github");
        assert!(attempt.address().contains("octo/proofread"), "{attempt:?}");
        assert_eq!(attempt.prepared().commit_id(), HEAD);
        assert_eq!(send.request.path, PATH);
        assert_eq!(send.base, "https://api.github.com");
        assert_eq!(send.provider, "github");
        assert!(
            send.accounts
                .as_ref()
                .is_some_and(|accounts| accounts.is_connected("github", &send.base)),
            "the host attaches the credential"
        );
        assert!(state.take_pending_send().is_none(), "once");
        let body: serde_json::Value = serde_json::from_str(&send.request.body).unwrap();
        assert_eq!(body["commit_id"], HEAD);
        assert_eq!(body["comments"][0]["body"], "Why TWO here?");

        // The forge accepted it; the provider says which review was created.
        assert!(state.finish_submit_send(
            send.generation,
            Ok(exchange::WriteResponse {
                status: 200,
                body: Some(b"{\"id\":7001}".to_vec())
            })
        ));
        let asked = state.side_requests("github", session).remove(0);
        assert!(matches!(asked.operation, ForgeOperation::Submitted { .. }));
        let created = data(&serde_json::json!({
            "schema": SUBMITTED_SCHEMA, "request": asked.generation, "provider": "github",
            "submitted": {"id": "7001", "url": "https://example.test/r/7001"},
        }));
        let Ok(Answer::Submitted(created)) = super::translate_answer(&created, &asked, &[]) else {
            panic!("the created review is read");
        };
        assert!(state.store_submitted(session, asked.generation, "github", created));
        let Some(ForgeSubmission::Accepted(sent)) = state.submission() else {
            panic!("{:?}", state.submission());
        };
        assert_eq!(sent.review_id(), Some("7001"));
        assert_eq!(sent.commit_id(), HEAD);
        assert_eq!(sent.verdict(), Verdict::Comment);
        assert_eq!(sent.summary(), "Mind this.");
        assert_eq!(sent.findings().len(), 1);
        assert_eq!(sent.findings()[0].text(), "Why TWO here?");
        assert!(sent.sent_at() > 0);
    }

    #[test]
    fn a_review_that_could_not_be_recorded_first_is_not_sent_and_says_so() {
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        let session = state.session_of("github");
        state
            .prepare_submission(submission(&[2], Verdict::Comment, "Mind this."))
            .unwrap();
        let asked = state.side_requests("github", session).remove(0);
        state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD));
        let asked = state.side_requests("github", session).remove(0);
        let write = prepared(&[2], Verdict::Comment, "Mind this.").unwrap();
        state.store_prepared(session, asked.generation, "github", write);
        assert!(state.sending_attempt().is_none(), "nothing is sending yet");
        state.confirm_submission();
        let asked = state.side_requests("github", session).remove(0);
        state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD));
        let send = state.take_pending_send().expect("sent now");
        assert!(!state.refuse_send(send.generation + 1, "stale".to_owned()));
        assert!(state.refuse_send(send.generation, "the disk is full".to_owned()));
        assert_eq!(
            state.submission(),
            Some(&ForgeSubmission::NotSubmitted {
                why: "the disk is full".to_owned()
            })
        );
        assert!(state.sending_attempt().is_none());
    }

    #[test]
    fn a_pull_request_that_moved_pauses_the_submission_before_and_after_the_confirmation() {
        for when in [false, true] {
            let mut state = submitting_state(all_operations());
            state.connect_account("github", "ghp_token").unwrap();
            let session = state.session_of("github");
            state
                .prepare_submission(submission(&[], Verdict::Approve, ""))
                .unwrap();
            let mut asked = state.side_requests("github", session).remove(0);
            if when {
                state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD));
                asked = state.side_requests("github", session).remove(0);
                let write = prepared(&[], Verdict::Approve, "").unwrap();
                assert!(state.store_prepared(session, asked.generation, "github", write));
                assert!(state.confirm_submission());
                asked = state.side_requests("github", session).remove(0);
            }
            state.store_revisions(session, asked.generation, "github", moved(BASE, NEWER));
            let Some(ForgeSubmission::Paused(moved)) = state.submission() else {
                panic!("{:?}", state.submission());
            };
            assert_eq!(moved.pinned(), (BASE, HEAD));
            assert_eq!(moved.now(), (BASE, NEWER));
            assert_eq!(moved.found_when_confirming(), when);
            assert!(state.take_pending_send().is_none(), "nothing is sent");
            assert!(
                !state.confirm_submission(),
                "a paused review cannot be confirmed"
            );
        }
    }

    #[test]
    fn a_review_the_forge_refuses_or_does_not_answer_is_never_reported_accepted() {
        for (outcome, expect_unknown) in [
            (
                Err(exchange::NoAnswer("the connection was lost".to_owned())),
                true,
            ),
            (Ok(rejected(422, "Unprocessable Entity")), false),
            (Ok(rejected(403, "Forbidden")), false),
        ] {
            let mut state = submitting_state(all_operations());
            state.connect_account("github", "ghp_token").unwrap();
            let session = state.session_of("github");
            state
                .prepare_submission(submission(&[], Verdict::Approve, ""))
                .unwrap();
            let asked = state.side_requests("github", session).remove(0);
            state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD));
            let asked = state.side_requests("github", session).remove(0);
            state.store_prepared(
                session,
                asked.generation,
                "github",
                prepared(&[], Verdict::Approve, "").unwrap(),
            );
            state.confirm_submission();
            let asked = state.side_requests("github", session).remove(0);
            state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD));
            let send = state.take_pending_send().unwrap();
            state.finish_submit_send(send.generation, outcome);
            match state.submission() {
                Some(ForgeSubmission::Unknown { why }) if expect_unknown => {
                    assert!(why.contains("not known whether"), "{why}");
                }
                Some(ForgeSubmission::NotSubmitted { why }) if !expect_unknown => {
                    assert!(why.contains("HTTP"), "{why}");
                }
                other => panic!("{other:?}"),
            }
            assert!(state.side_requests("github", session).is_empty());
        }
    }

    #[test]
    fn a_recheck_or_preparation_that_fails_sends_nothing_and_cancelling_or_opening_drops_it() {
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        state
            .prepare_submission(submission(&[], Verdict::Approve, ""))
            .unwrap();
        let generation = current(&state);
        assert!(state.fail_side(
            generation,
            ForgeFailure::new(ForgeFailureKind::Unreachable, "Couldn't reach GitHub.")
        ));
        assert!(matches!(
            state.submission(),
            Some(ForgeSubmission::Failed(_))
        ));
        assert!(state.take_pending_send().is_none());

        // The reviewer may try again after a failure.
        state
            .prepare_submission(submission(&[], Verdict::Approve, ""))
            .unwrap();
        state.cancel_submission();
        assert!(state.submission().is_none(), "cancelled: nothing is kept");

        // Opening another review drops what was being prepared for this one.
        state
            .prepare_submission(submission(&[], Verdict::Approve, ""))
            .unwrap();
        state
            .request_open("https://github.com/octo/proofread/pull/13")
            .unwrap();
        assert!(state.submission().is_none());
    }

    #[test]
    fn a_review_whose_answer_stopped_before_the_post_is_let_go_when_the_reviewer_leaves() {
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        let session = state.session_of("github");
        state
            .prepare_submission(submission(&[], Verdict::Approve, ""))
            .unwrap();
        let asked = state.side_requests("github", session).remove(0);
        state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD));
        let asked = state.side_requests("github", session).remove(0);
        state.store_prepared(
            session,
            asked.generation,
            "github",
            prepared(&[], Verdict::Approve, "").unwrap(),
        );
        assert!(state.confirm_submission());
        assert_eq!(
            state.submission(),
            Some(&ForgeSubmission::Checking { before_send: true }),
            "the review is confirmed and nothing has been posted"
        );

        // The check before sending never answers. Leaving lets go of the
        // attempt: nothing was posted, and the host must not be held forever.
        state.cancel_submission();
        assert!(state.submission().is_none(), "nothing was posted");
        assert!(state.sending_attempt().is_none());
        assert!(state.side_requests("github", session).is_empty());
        state
            .prepare_submission(submission(&[], Verdict::Approve, ""))
            .expect("another review can be prepared afterwards");
    }

    /// Takes `state` from preparing the review to the moment its request is
    /// about to leave.
    fn about_to_post(state: &mut ForgeState) -> SendJob {
        let session = state.session_of("github");
        state
            .prepare_submission(submission(&[], Verdict::Approve, ""))
            .unwrap();
        let asked = state.side_requests("github", session).remove(0);
        state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD));
        let asked = state.side_requests("github", session).remove(0);
        state.store_prepared(
            session,
            asked.generation,
            "github",
            prepared(&[], Verdict::Approve, "").unwrap(),
        );
        assert!(state.confirm_submission());
        let asked = state.side_requests("github", session).remove(0);
        state.store_revisions(session, asked.generation, "github", moved(BASE, HEAD));
        let send = state.take_pending_send().expect("about to send");
        assert_eq!(state.submission(), Some(&ForgeSubmission::Sending));
        send
    }

    /// Declares the same provider again, as a reloaded plugin would.
    fn reload_provider(state: &mut ForgeState) -> u64 {
        state.begin_load("dev.proofread.github");
        let session = state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(all_operations()),
                    verdicts: vec![Verdict::Comment, Verdict::Approve],
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some("https://api.github.com".to_owned()),
                    source: None,
                },
            )
            .expect("declared again");
        state.finish_load("dev.proofread.github");
        session
    }

    #[test]
    fn a_posted_review_is_not_recalled_by_leaving_opening_another_or_unloading() {
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        let send = about_to_post(&mut state);

        // It is already out: leaving, opening another review and unloading the
        // provider do not recall it, and its answer is still read here.
        state.cancel_submission();
        assert_eq!(state.submission(), Some(&ForgeSubmission::Sending));
        let address = state.submission_address().expect("still the same attempt");
        state
            .request_open("https://github.com/octo/proofread/pull/13")
            .unwrap();
        assert_eq!(state.submission(), Some(&ForgeSubmission::Sending));
        assert_eq!(state.submission_address(), Some(address));
        state.unload("dev.proofread.github");
        assert_eq!(
            state.submission(),
            Some(&ForgeSubmission::Sending),
            "the post that left is still waited for"
        );
        assert!(
            state.sending_attempt().is_some(),
            "the posted attempt keeps its own address"
        );

        // The request that already left still settles, but no provider can say
        // which review was created: it is accepted without that.
        assert!(state.finish_submit_send(
            send.generation,
            Ok(exchange::WriteResponse {
                status: 200,
                body: Some(b"{\"id\":7001}".to_vec())
            })
        ));
        match state.submission() {
            Some(ForgeSubmission::Accepted(sent)) => {
                assert_eq!(sent.review_id(), None, "no one could say which one");
            }
            other => panic!("not the accepted answer: {other:?}"),
        }
        assert!(
            state.submit.job.is_none(),
            "nothing is left for a provider to answer"
        );
        assert!(state.sending_attempt().is_none());
        assert!(state.take_pending_send().is_none(), "nothing is sent again");
        let reloaded = reload_provider(&mut state);
        assert!(
            state.side_requests("github", reloaded).is_empty(),
            "a replacement provider has nothing of the older attempt to answer"
        );
        state
            .prepare_submission(submission(&[], Verdict::Approve, ""))
            .expect("a fresh review can be prepared after the reload");
    }

    #[test]
    fn an_accepted_review_settles_when_its_provider_unloads_while_decoding() {
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        let send = about_to_post(&mut state);

        // The forge accepted it and its provider was asked which review it
        // made; that answer has not been read.
        assert!(state.finish_submit_send(
            send.generation,
            Ok(exchange::WriteResponse {
                status: 200,
                body: Some(b"{\"id\":7001}".to_vec())
            })
        ));
        assert!(
            matches!(
                state.submit.job.as_ref().map(|job| &job.request.operation),
                Some(ForgeOperation::Submitted { .. })
            ),
            "the answer was being read back"
        );

        // Unloading now ends the attempt as accepted without the optional
        // identity, rather than leaving it stranded for a replacement load.
        state.unload("dev.proofread.github");
        match state.submission() {
            Some(ForgeSubmission::Accepted(sent)) => {
                assert_eq!(sent.review_id(), None, "nobody could name the review");
                assert_eq!(sent.destination(), "Review on octo/proofread#12 on GitHub");
            }
            other => panic!("not accepted: {other:?}"),
        }
        assert!(
            state.submit.job.is_none(),
            "no read-back job survives the unload"
        );
        assert!(state.take_pending_send().is_none(), "nothing is sent again");
        let reloaded = reload_provider(&mut state);
        assert!(
            state.side_requests("github", reloaded).is_empty(),
            "a replacement provider cannot answer for the older attempt"
        );
        state
            .prepare_submission(submission(&[], Verdict::Approve, ""))
            .expect("a fresh review can be prepared after the reload");
    }

    #[test]
    fn a_reload_before_the_answer_cannot_take_the_older_attempt() {
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        let send = about_to_post(&mut state);

        // The provider goes away and comes back before the request that left
        // is answered.
        state.unload("dev.proofread.github");
        let reloaded = reload_provider(&mut state);
        assert!(state.finish_submit_send(
            send.generation,
            Ok(exchange::WriteResponse {
                status: 200,
                body: Some(b"{\"id\":7001}".to_vec())
            })
        ));
        assert!(
            matches!(state.submission(), Some(ForgeSubmission::Accepted(sent)) if sent.review_id().is_none()),
            "accepted without an identity the reloaded provider could invent"
        );
        assert!(
            state.side_requests("github", reloaded).is_empty(),
            "the reloaded provider is asked nothing about it"
        );
    }

    #[test]
    fn a_posted_review_that_is_rejected_or_unanswered_still_says_so_after_unloading() {
        // A rejection is a known answer and stays one.
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        let send = about_to_post(&mut state);
        state.unload("dev.proofread.github");
        assert!(state.finish_submit_send(send.generation, Ok(rejected(422, "nope"))));
        assert!(
            matches!(
                state.submission(),
                Some(ForgeSubmission::NotSubmitted { why }) if why.contains("HTTP")
            ),
            "a refusal is not turned into an acceptance: {:?}",
            state.submission()
        );

        // No answer at all is still not known either way.
        let mut state = submitting_state(all_operations());
        state.connect_account("github", "ghp_token").unwrap();
        let send = about_to_post(&mut state);
        state.unload("dev.proofread.github");
        assert!(state.finish_submit_send(
            send.generation,
            Err(exchange::NoAnswer("the connection was lost".to_owned()))
        ));
        assert!(
            matches!(
                state.submission(),
                Some(ForgeSubmission::Unknown { why }) if why.contains("not known whether")
            ),
            "an unanswered post is not called accepted: {:?}",
            state.submission()
        );
    }

    #[test]
    fn a_provider_that_submits_declares_its_verdicts() {
        let mut state = ForgeState::default();
        state.begin_load("dev.example.forge");
        let refused = state
            .register_provider(
                "example",
                "Example",
                ProviderOptions {
                    operations: Some(vec![ForgeCapability::Submit]),
                    ..ProviderOptions::default()
                },
            )
            .unwrap_err();
        assert!(refused.contains("verdicts"), "{refused}");
        state
            .register_provider(
                "example",
                "Example",
                ProviderOptions {
                    operations: Some(vec![ForgeCapability::Submit]),
                    verdicts: vec![Verdict::Approve],
                    ..ProviderOptions::default()
                },
            )
            .unwrap();
        assert_eq!(state.providers()[0].verdicts(), [Verdict::Approve]);
    }
}
