use std::collections::VecDeque;

use proofread_forge_protocol::{Act, Acted};
use proofread_review_discussion::ThreadId;

use super::discussion::{
    ForgeThreads, Job, PreparedWrite, ReplyRefusal, Slot, Write, explain_rejection,
    rejects_the_account,
};
use super::*;

const MAX_WAITING_ACTS: usize = 16;

/// A change to a thread or a comment that carries no text, so it is sent when
/// it is asked for: there is nothing to read through first, and it can be taken
/// back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeAct {
    Resolve {
        thread: ThreadId,
        resolved: bool,
    },
    React {
        thread: ThreadId,
        comment: String,
        key: String,
        add: bool,
    },
}

impl ForgeAct {
    pub fn thread(&self) -> &ThreadId {
        match self {
            Self::Resolve { thread, .. } | Self::React { thread, .. } => thread,
        }
    }

    /// Whether both change the same thing, in whichever direction.
    fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Resolve { thread, .. }, Self::Resolve { thread: other, .. }) => thread == other,
            (
                Self::React {
                    thread,
                    comment,
                    key,
                    ..
                },
                Self::React {
                    thread: other_thread,
                    comment: other_comment,
                    key: other_key,
                    ..
                },
            ) => (thread, comment, key) == (other_thread, other_comment, other_key),
            _ => false,
        }
    }
}

/// An act with the forge's own name of what it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NamedAct {
    pub(super) act: ForgeAct,
    pub(super) handle: String,
}

impl NamedAct {
    pub(super) fn asked(&self) -> Act<'_> {
        match &self.act {
            ForgeAct::Resolve { resolved, .. } => Act::Resolve {
                thread: &self.handle,
                resolved: *resolved,
            },
            ForgeAct::React { key, add, .. } => Act::React {
                comment: &self.handle,
                key,
                add: *add,
            },
        }
    }

    pub(super) fn name(&self) -> &'static str {
        match self.act {
            ForgeAct::Resolve { .. } => "resolve",
            ForgeAct::React { .. } => "react",
        }
    }

    pub(super) fn json(&self, url: &str) -> serde_json::Value {
        match self.asked() {
            Act::Resolve { thread, resolved } => serde_json::json!({
                "kind": "resolve", "url": url, "thread": thread, "resolved": resolved,
            }),
            Act::React { comment, key, add } => serde_json::json!({
                "kind": "react", "url": url, "comment": comment, "reaction": key, "add": add,
            }),
        }
    }

    pub(super) fn acted_json(&self, url: &str) -> serde_json::Value {
        serde_json::json!({"kind": "acted", "url": url, "of": self.name()})
    }
}

/// An act that did not do what it was asked to, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActProblem {
    pub act: ForgeAct,
    pub why: String,
    /// Whether the change may have been made all the same.
    pub unknown: bool,
    /// Whether another account, or more access for this one, is what helps.
    pub needs_account: bool,
}

/// One act is made at a time, in the order they were asked for.
#[derive(Default)]
pub(super) struct ActState {
    waiting: VecDeque<NamedAct>,
    pub(super) job: Option<Job>,
    sent: bool,
    send: Option<SendJob>,
    problems: Vec<ActProblem>,
}

impl ForgeState {
    pub(super) fn forget_acts(&mut self) {
        self.acts = ActState::default();
    }

    /// Every act that was asked for and is not answered yet.
    pub(crate) fn pending_acts(&self) -> Vec<ForgeAct> {
        self.acts
            .waiting
            .iter()
            .map(|named| named.act.clone())
            .collect()
    }

    pub(crate) fn act_problems(&self) -> &[ActProblem] {
        &self.acts.problems
    }

    pub(crate) fn dismiss_act_problem(&mut self, act: &ForgeAct) {
        self.touch();
        self.acts
            .problems
            .retain(|problem| !problem.act.same_target(act));
    }

    pub(crate) fn begin_act(&mut self, act: ForgeAct) -> Result<(), ReplyRefusal> {
        let unavailable = |why: &str| Err(ReplyRefusal::Unavailable(why.to_owned()));
        let Some((provider, _)) = self.opened_url() else {
            return unavailable("There is no opened pull request to change.");
        };
        let Some(declared) = self.provider(&provider) else {
            return unavailable("The provider is not loaded.");
        };
        let title = declared.title.clone();
        let supported = match &act {
            ForgeAct::Resolve { .. } => declared.supports(ForgeCapability::Resolve),
            ForgeAct::React { key, .. } => {
                declared.supports(ForgeCapability::React)
                    && declared.reactions.iter().any(|choice| &choice.key == key)
            }
        };
        if !supported {
            return Err(ReplyRefusal::Unavailable(format!(
                "{title} does not take this change from Proofread."
            )));
        }
        if !self.account_connected(&provider) {
            return Err(ReplyRefusal::AccountRequired);
        }
        let thread = match &self.threads {
            Some(ForgeThreads::Loaded(set)) => set.thread(act.thread()),
            _ => None,
        };
        let handle = match &act {
            ForgeAct::Resolve { .. } => thread
                .and_then(|thread| thread.state())
                .map(|state| state.handle.clone()),
            ForgeAct::React { comment, .. } => thread
                .and_then(|thread| thread.comments().iter().find(|held| held.id() == comment))
                .and_then(|comment| comment.handle().map(str::to_owned)),
        };
        let Some(handle) = handle else {
            return Err(ReplyRefusal::Unavailable(format!(
                "{title} did not say how to change this. Read the threads again."
            )));
        };
        if self
            .acts
            .waiting
            .iter()
            .any(|named| named.act.same_target(&act))
        {
            return Ok(());
        }
        if self.acts.waiting.len() >= MAX_WAITING_ACTS {
            return unavailable("Other changes are still being sent. Try again in a moment.");
        }
        self.dismiss_act_problem(&act);
        self.acts.waiting.push_back(NamedAct { act, handle });
        if self.acts.job.is_none() {
            self.start_next_act();
        }
        Ok(())
    }

    fn act_job(&mut self, operation: ForgeOperation, responses: Vec<ProviderResponse>) {
        let Some((provider, _)) = self.opened_url() else {
            return;
        };
        let Some(declared) = self.provider(&provider) else {
            return;
        };
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.acts.job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation,
            },
            responses,
        ));
    }

    fn start_next_act(&mut self) {
        self.acts.job = None;
        self.acts.sent = false;
        self.acts.send = None;
        if let Some(act) = self.acts.waiting.front().cloned()
            && let Some((_, url)) = self.opened_url()
        {
            self.act_job(ForgeOperation::Act { url, act }, Vec::new());
        }
    }

    /// The forge may have made the change in front without saying so.
    fn end_act_unknown(&mut self, title: &str, what_happened: &str) {
        self.end_act(Some(format!(
            "{title} {what_happened}, so it is not known whether it made the change. The threads \
             are being read again."
        )));
        if let Some(problem) = self.acts.problems.last_mut() {
            problem.unknown = true;
        }
        self.reread_threads();
    }

    /// What threads just read say about changes that were not known to be made.
    pub(super) fn settle_unknown_acts(&mut self) {
        let Some(ForgeThreads::Loaded(set)) = &self.threads else {
            return;
        };
        self.acts.problems.retain_mut(|problem| {
            if !problem.unknown {
                return true;
            }
            let made = set
                .thread(problem.act.thread())
                .and_then(|thread| match &problem.act {
                    ForgeAct::Resolve { resolved, .. } => {
                        thread.state().map(|state| state.resolved == *resolved)
                    }
                    ForgeAct::React {
                        comment, key, add, ..
                    } => thread
                        .comments()
                        .iter()
                        .find(|held| held.id() == comment)
                        .map(|held| has_mine(held.reactions(), key) == *add),
                });
            match made {
                Some(true) => return false,
                Some(false) => {
                    problem.unknown = false;
                    problem.why = "There was no clear answer, and the threads read since show \
                                   that the change was not made."
                        .to_owned();
                }
                None => {
                    problem.why = "There was no clear answer, and the threads read since do not \
                                   say whether the change was made."
                        .to_owned();
                }
            }
            true
        });
    }

    pub(super) fn unknown_acts_stay_unknown(&mut self) {
        for problem in self.acts.problems.iter_mut().filter(|held| held.unknown) {
            problem.why = "It is not known whether the change was made: there was no clear \
                           answer, and the threads could not be read again. Read them again from \
                           the Threads tab."
                .to_owned();
        }
    }

    /// Threads being read were asked for before a change that was just made,
    /// so that answer may still hold what was there before it.
    pub(super) fn reread_if_outrun(&mut self) {
        if self
            .threads_job
            .as_ref()
            .is_some_and(|job| !job.answered && (job.fetching || job.round > 0))
        {
            self.reread_threads();
        }
    }

    /// What was asked for with another account, and not sent, is not sent with
    /// the one there is now.
    pub(super) fn drop_unsent_acts(&mut self) {
        let sent = usize::from(self.acts.sent);
        if self.acts.waiting.len() <= sent {
            return;
        }
        let unsent = self.acts.waiting.split_off(sent);
        self.acts
            .problems
            .extend(unsent.into_iter().map(|named| ActProblem {
                act: named.act,
                why: "Nothing was sent: the account was changed first. Choose it again.".to_owned(),
                unknown: false,
                needs_account: false,
            }));
        if sent == 0 {
            self.start_next_act();
        }
        self.touch();
    }

    /// What an account is wanted for no more. None of it is asked again by
    /// itself.
    pub(super) fn settle_acts_for_account(&mut self) -> bool {
        let before = self.acts.problems.len();
        self.acts.problems.retain(|problem| !problem.needs_account);
        let settled = self.acts.problems.len() < before;
        if settled {
            self.touch();
        }
        settled
    }

    /// The act in front is over: the next one starts.
    fn end_act(&mut self, problem: Option<String>) {
        self.touch();
        if let Some(named) = self.acts.waiting.pop_front()
            && let Some(why) = problem
        {
            self.acts.problems.push(ActProblem {
                act: named.act,
                why,
                unknown: false,
                needs_account: false,
            });
        }
        self.start_next_act();
    }

    pub(super) fn store_prepared_act(&mut self, prepared: &PreparedWrite) -> bool {
        let Some(job) = self.acts.job.as_mut() else {
            return false;
        };
        if self.acts.sent || !matches!(job.request.operation, ForgeOperation::Act { .. }) {
            return false;
        }
        job.answered = true;
        let (provider, generation) = (job.request.provider.clone(), job.request.generation);
        let Some(base) = self.api_base(&provider) else {
            return false;
        };
        self.touch();
        let token_file = self.token_file_of(&provider);
        if let Some(job) = self.acts.job.as_mut() {
            job.token_file = token_file;
        }
        self.acts.sent = true;
        self.acts.send = Some(SendJob {
            generation,
            base,
            accounts: self.accounts.clone(),
            provider,
            request: exchange::WriteRequest {
                path: prepared.path().to_owned(),
                body: prepared.body().to_string(),
                accept: prepared.accept().map(str::to_owned),
            },
        });
        true
    }

    pub(crate) fn take_pending_act(&mut self) -> Option<SendJob> {
        self.acts.send.take()
    }

    pub(crate) fn finish_act(
        &mut self,
        generation: u64,
        outcome: Result<exchange::WriteResponse, exchange::NoAnswer>,
    ) -> bool {
        if self.slot_of(generation) != Some(Slot::Act) || !self.acts.sent {
            return false;
        }
        let Some(request) = self.acts.job.as_ref().map(|job| job.request.clone()) else {
            return false;
        };
        let ForgeOperation::Act { url, act } = request.operation else {
            return false;
        };
        match outcome {
            Err(exchange::NoAnswer(reason)) => {
                self.end_act_unknown(&request.title, &format!("did not answer ({reason})"));
            }
            Ok(response) if response.status >= 500 => {
                let what = format!("answered with an error (HTTP {})", response.status);
                self.end_act_unknown(&request.title, &what);
            }
            Ok(response)
                if (200..300).contains(&response.status)
                    && !response.body.as_deref().is_some_and(is_json) =>
            {
                self.end_act_unknown(&request.title, "gave an answer that could not be read");
            }
            Ok(response) if (200..300).contains(&response.status) => {
                self.touch();
                // It may be refused in an answer of 200 all the same.
                self.learn_taken(Slot::Act);
                self.act_job(
                    ForgeOperation::Acted { url, act },
                    vec![ProviderResponse {
                        id: "acted".to_owned(),
                        status: response.status,
                        authenticated: true,
                        body_use: BodyUse::Text,
                        body: response.body,
                        link: None,
                    }],
                );
            }
            Ok(response) => {
                let why = explain_rejection(&request.title, &response, Write::Act);
                self.learn_from_write(Slot::Act, &response, &why);
                self.end_act(Some(why));
                if let Some(problem) = self.acts.problems.last_mut() {
                    problem.needs_account = rejects_the_account(&response);
                }
            }
        }
        true
    }

    pub(crate) fn store_acted(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        acted: Acted,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Act) || !self.acts.sent {
            return false;
        }
        let Some(named) = self.acts.waiting.front().cloned() else {
            return false;
        };
        let title = self
            .acts
            .job
            .as_ref()
            .map(|job| job.request.title.clone())
            .unwrap_or_default();
        let thread = match self.threads.as_mut() {
            Some(ForgeThreads::Loaded(set)) => set.thread_mut(named.act.thread()),
            _ => None,
        };
        let problem = match (&named.act, acted) {
            (ForgeAct::Resolve { resolved, .. }, Acted::State(state))
                if state.handle == named.handle =>
            {
                let as_asked = state.resolved == *resolved;
                if let Some(thread) = thread {
                    thread.set_state(state);
                }
                (!as_asked).then(|| {
                    format!(
                        "{title} answered that the thread is still {}.",
                        if *resolved { "unresolved" } else { "resolved" }
                    )
                })
            }
            (
                ForgeAct::React {
                    comment, key, add, ..
                },
                Acted::Reactions(reactions),
            ) => {
                let as_asked = has_mine(&reactions, key) == *add;
                if let Some(comment) = thread.and_then(|thread| thread.comment_mut(comment)) {
                    // The answer says how many, not who.
                    let reactions = reactions
                        .into_iter()
                        .map(|mut reaction| {
                            if reaction.names.is_empty()
                                && let Some(held) = comment
                                    .reactions()
                                    .iter()
                                    .find(|held| held.key == reaction.key)
                                // One of the names is the reviewer's own.
                                && (reaction.mine || !held.mine)
                            {
                                reaction.names = held.names.clone();
                            }
                            reaction
                        })
                        .collect();
                    comment.set_reactions(reactions);
                }
                (!as_asked).then(|| {
                    format!(
                        "{title} answered that your reaction is still {}.",
                        if *add { "not there" } else { "there" }
                    )
                })
            }
            _ => Some(format!("{title}'s answer was about something else.")),
        };
        if problem.is_none()
            && let Some(evidence) = self.evidence_of(Slot::Act)
        {
            self.learn_done(&evidence);
        }
        self.end_act(problem);
        self.reread_if_outrun();
        true
    }

    pub(super) fn fail_act(&mut self, failure: &ForgeFailure) {
        let why = if self.acts.sent {
            failure.message().to_owned()
        } else {
            format!("Nothing was sent. {}", failure.message())
        };
        let sent = self.acts.sent;
        self.end_act(Some(why));
        if let Some(problem) = self.acts.problems.last_mut() {
            problem.needs_account = failure.kind().is_about_the_account();
        }
        if sent {
            self.reread_threads();
        }
    }
}

fn has_mine(reactions: &[proofread_review_discussion::Reaction], key: &str) -> bool {
    reactions
        .iter()
        .any(|reaction| reaction.key == key && reaction.mine)
}

fn is_json(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review_discussion::{
        Reaction, SharedThread, ThreadComment, ThreadLocation, ThreadSet, ThreadState, Truncation,
    };
    use proofread_review_id::ReviewId;

    const RESOLVE: &str = "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) \
                           { thread { id } } }";
    const ADD: &str = "mutation($c: ID!, $r: ReactionContent!) { addReaction(input: \
                       {subjectId: $c, content: $r}) { subject { id } } }";

    fn thread_state(resolved: bool) -> ThreadState {
        ThreadState {
            handle: "T1".to_owned(),
            resolved,
            by: resolved.then(|| "grace".to_owned()),
            may_change: true,
        }
    }

    fn resolve(resolved: bool) -> ForgeAct {
        ForgeAct::Resolve {
            thread: ThreadId::new("github", "1001"),
            resolved,
        }
    }

    fn react(key: &str) -> ForgeAct {
        ForgeAct::React {
            thread: ThreadId::new("github", "1001"),
            comment: "1001".to_owned(),
            key: key.to_owned(),
            add: true,
        }
    }

    /// An opened pull request with one unresolved thread and an account.
    struct Opened {
        state: ForgeState,
        token: u64,
    }

    fn opened(operations: Vec<ForgeCapability>) -> Opened {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "proofread-forge-acts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut state = ForgeState::default();
        state.configure(
            AccountStore::in_data_home(Some(&directory)),
            BTreeMap::new(),
        );
        state.begin_load("dev.proofread.github");
        let choice = |key: &str| ReactionChoice {
            key: key.to_owned(),
            sign: "+".to_owned(),
            name: key.to_lowercase(),
        };
        let token = state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(operations),
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some("https://api.github.com".to_owned()),
                    reactions: vec![choice("HEART"), choice("EYES")],
                    ..ProviderOptions::default()
                },
            )
            .expect("declared");
        state.finish_load("dev.proofread.github");
        state
            .request_open("https://github.com/octo/proofread/pull/12")
            .expect("opens");
        let comment = ThreadComment::new("1001", "ada", "2026-01-02T03:04:05Z", "Why?", None)
            .with_handle(Some("C1".to_owned()));
        let thread = SharedThread::new(
            ThreadId::new("github", "1001"),
            ThreadLocation::File {
                path: "src/lib.rs".to_owned(),
            },
            vec![comment],
        )
        .unwrap()
        .with_state(Some(thread_state(false)));
        state.threads = Some(ForgeThreads::Loaded(ThreadSet::new(
            "github",
            ReviewId::new("github:octo/proofread#12"),
            vec![thread],
            Vec::new(),
            Truncation::default(),
        )));
        Opened { state, token }
    }

    const ALL: [ForgeCapability; 4] = [
        ForgeCapability::Open,
        ForgeCapability::Threads,
        ForgeCapability::Resolve,
        ForgeCapability::React,
    ];

    fn connected() -> Opened {
        let mut opened = opened(ALL.to_vec());
        opened.state.connect_account("github", "ghp_token").unwrap();
        opened
    }

    impl Opened {
        fn resolved(&self) -> bool {
            let Some(ForgeThreads::Loaded(set)) = self.state.threads() else {
                panic!("the threads are on show");
            };
            set.threads()[0].is_resolved()
        }

        /// What the provider was asked, and its answer handed back.
        fn prepare(&mut self, document: &str, variables: serde_json::Value) -> Result<(), String> {
            let request = self.asked();
            let body = serde_json::json!({"query": document, "variables": variables});
            let answer = serde_json::json!({
                "schema": "proofread.forge-write/1",
                "request": request.generation,
                "provider": "github",
                "write": {
                    "method": "POST", "path": "/graphql", "body": body, "destination": "x",
                },
            });
            let Answer::Prepared(prepared) = proofread_forge_protocol::translate_answer(
                &value_of(&answer),
                &expected(&request),
                "GitHub",
                &[],
            )?
            else {
                panic!("a prepared write");
            };
            assert!(
                self.state
                    .store_prepared(self.token, request.generation, "github", prepared)
            );
            Ok(())
        }

        fn asked(&self) -> ForgeRequest {
            self.state
                .side_requests("github", self.token)
                .into_iter()
                .find(|request| {
                    matches!(
                        request.operation,
                        ForgeOperation::Act { .. } | ForgeOperation::Acted { .. }
                    )
                })
                .expect("the provider is asked")
        }

        fn answer(&mut self, status: u16, body: &str) {
            let send = self.state.take_pending_act().expect("it is sent at once");
            assert!(self.state.finish_act(
                send.generation,
                Ok(exchange::WriteResponse {
                    status,
                    body: Some(body.as_bytes().to_vec()),
                })
            ));
        }
    }

    fn value_of(json: &serde_json::Value) -> proofread_forge_protocol::Value {
        use proofread_forge_protocol::Value;
        match json {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(value) => Value::Boolean(*value),
            serde_json::Value::Number(value) => Value::Number(value.as_f64().unwrap()),
            serde_json::Value::String(value) => Value::String(value.clone()),
            serde_json::Value::Array(items) => Value::Array(items.iter().map(value_of).collect()),
            serde_json::Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(name, value)| (name.clone(), value_of(value)))
                    .collect(),
            ),
        }
    }

    #[test]
    fn a_thread_is_resolved_only_once_the_forge_says_so() {
        let mut opened = connected();
        opened.state.begin_act(resolve(true)).unwrap();
        assert_eq!(opened.state.pending_acts(), [resolve(true)]);
        assert!(opened.state.take_pending_act().is_none(), "not prepared");
        opened
            .prepare(RESOLVE, serde_json::json!({"id": "T1"}))
            .unwrap();
        opened.answer(200, "{}");
        assert!(!opened.resolved(), "a 2xx alone says nothing");
        let request = opened.asked();
        assert!(opened.state.store_acted(
            opened.token,
            request.generation,
            "github",
            Acted::State(thread_state(true)),
        ));
        assert!(opened.resolved());
        assert!(opened.state.pending_acts().is_empty());
        assert!(opened.state.act_problems().is_empty());
        assert!(
            opened
                .state
                .side_requests("github", opened.token)
                .is_empty(),
            "and nothing more is asked"
        );
    }

    #[test]
    fn a_refusal_in_a_200_answer_is_a_problem_and_changes_nothing() {
        let mut opened = connected();
        opened.state.begin_act(resolve(true)).unwrap();
        opened
            .prepare(RESOLVE, serde_json::json!({"id": "T1"}))
            .unwrap();
        opened.answer(200, r#"{"errors": [{"type": "FORBIDDEN"}]}"#);
        let generation = opened.asked().generation;
        opened.state.fail_side(
            generation,
            ForgeFailure::other("GitHub refused this token."),
        );
        assert!(!opened.resolved());
        assert_eq!(
            opened.state.act_problems(),
            [ActProblem {
                act: resolve(true),
                why: "GitHub refused this token.".to_owned(),
                unknown: false,
                needs_account: false,
            }]
        );
        opened.state.dismiss_act_problem(&resolve(false));
        assert!(opened.state.act_problems().is_empty());
    }

    #[test]
    fn a_change_refused_for_the_account_says_so_until_there_is_another() {
        for (status, body, needs_account) in [
            (401, r#"{"message": "Bad credentials"}"#, true),
            (403, r#"{"message": "Resource not accessible"}"#, true),
            (
                403,
                r#"{"message": "You have exceeded a secondary rate limit"}"#,
                false,
            ),
            (500, "{}", false),
        ] {
            let mut opened = connected();
            opened.state.begin_act(resolve(true)).unwrap();
            opened
                .prepare(RESOLVE, serde_json::json!({"id": "T1"}))
                .unwrap();
            opened.answer(status, body);
            assert_eq!(
                opened.state.act_problems()[0].needs_account,
                needs_account,
                "{body}"
            );
            opened.state.connect_account("github", "ghp_new").unwrap();
            assert_eq!(opened.state.retry_for_account("github"), needs_account);
            assert_eq!(opened.state.act_problems().is_empty(), needs_account);
            assert!(opened.state.pending_acts().is_empty(), "nothing is resent");
            assert!(opened.state.take_pending_act().is_none());
        }
    }

    #[test]
    fn a_change_asked_for_with_another_account_is_not_sent_with_the_new_one() {
        let mut opened = connected();
        opened.state.begin_act(resolve(true)).unwrap();
        opened.state.connect_account("github", "ghp_new").unwrap();
        assert!(opened.state.pending_acts().is_empty());
        assert!(
            opened
                .state
                .side_requests("github", opened.token)
                .is_empty()
        );
        let [problem] = opened.state.act_problems() else {
            panic!("it is said once");
        };
        assert!(problem.why.contains("Nothing was sent"), "{}", problem.why);

        let mut opened = connected();
        opened.state.begin_act(resolve(true)).unwrap();
        opened
            .prepare(RESOLVE, serde_json::json!({"id": "T1"}))
            .unwrap();
        opened.state.disconnect_account("github").unwrap();
        assert_eq!(opened.state.pending_acts().len(), 1, "it was sent already");
        assert!(opened.state.act_problems().is_empty());
    }

    #[test]
    fn a_provider_cannot_send_a_change_that_was_not_asked_for() {
        let mut opened = connected();
        assert!(opened.state.take_pending_act().is_none());
        opened.state.begin_act(resolve(true)).unwrap();
        for (document, variables) in [
            (RESOLVE, serde_json::json!({"id": "T2"})),
            (
                "mutation($id: ID!) { deleteRef(input: {refId: $id}) { x } }",
                serde_json::json!({"id": "T1"}),
            ),
            (ADD, serde_json::json!({"c": "C1", "r": "HEART"})),
        ] {
            let error = opened.prepare(document, variables).expect_err(document);
            assert!(error.contains("refused"), "{error}");
            assert!(opened.state.take_pending_act().is_none());
        }
    }

    /// With the review itself read, so that its threads can be read again.
    fn with_review() -> Opened {
        let mut opened = connected();
        opened.state.reviews = Some(std::sync::Arc::new(ReviewSet::new(
            proofread_review_id::ReviewSource::new(
                proofread_review::ReviewSourceId::new("github"),
                "GitHub",
                proofread_review_id::SourceProvenance::Extension,
            ),
            [proofread_review::Review::new(
                proofread_review::ReviewMetadata::new(
                    ReviewId::new("github:octo/proofread#12"),
                    "A title",
                    "context",
                ),
                [],
            )],
        )));
        opened
    }

    impl Opened {
        fn sent(act: ForgeAct, document: &str, variables: serde_json::Value) -> Self {
            let mut opened = with_review();
            opened.state.begin_act(act).unwrap();
            opened.prepare(document, variables).unwrap();
            opened
        }

        fn sent_resolve() -> Self {
            Self::sent(resolve(true), RESOLVE, serde_json::json!({"id": "T1"}))
        }

        fn rereads(&self) -> bool {
            self.state
                .side_requests("github", self.token)
                .iter()
                .any(|request| matches!(request.operation, ForgeOperation::Threads { .. }))
        }

        /// The threads read again, with the one thread in `state`.
        fn read_again(&mut self, state: Option<ThreadState>) {
            let generation = self
                .state
                .side_requests("github", self.token)
                .iter()
                .find(|request| matches!(request.operation, ForgeOperation::Threads { .. }))
                .expect("being read")
                .generation;
            let Some(ForgeThreads::Loaded(set)) = self.state.threads() else {
                panic!("loaded");
            };
            let threads = set
                .threads()
                .iter()
                .map(|thread| thread.clone().with_state(state.clone()))
                .collect();
            let set = ThreadSet::new(
                "github",
                ReviewId::new("github:octo/proofread#12"),
                threads,
                Vec::new(),
                Truncation::default(),
            );
            assert!(
                self.state
                    .store_threads(self.token, generation, "github", set)
            );
        }
    }

    #[test]
    fn threads_read_again_settle_a_change_that_was_not_known_to_be_made() {
        for (state, left) in [
            (Some(thread_state(true)), None),
            (Some(thread_state(false)), Some(false)),
            (None, Some(true)),
        ] {
            let mut opened = Opened::sent_resolve();
            opened.answer(502, "<html>");
            assert!(opened.state.act_problems()[0].unknown);
            opened.read_again(state);
            let problems = opened.state.act_problems();
            assert_eq!(problems.first().map(|problem| problem.unknown), left);
            assert!(
                problems
                    .iter()
                    .all(|problem| !problem.why.contains("being read")),
                "{problems:?}"
            );
        }
    }

    #[test]
    fn an_answer_that_is_cut_short_says_nothing_about_the_change() {
        let mut opened = Opened::sent_resolve();
        opened.answer(200, r#"{"data": {"resolveRev"#);
        assert!(opened.state.act_problems()[0].unknown);
        assert!(opened.rereads());
    }

    #[test]
    fn threads_that_cannot_be_read_again_leave_the_change_unknown() {
        let mut opened = Opened::sent_resolve();
        opened.answer(502, "");
        let generation = opened
            .state
            .side_requests("github", opened.token)
            .first()
            .expect("being read")
            .generation;
        opened
            .state
            .fail_side(generation, ForgeFailure::other("no network"));
        let problem = &opened.state.act_problems()[0];
        assert!(problem.unknown && problem.why.contains("could not be read again"));
        assert!(!opened.resolved(), "what was read before stays on show");
    }

    #[test]
    fn an_answer_without_the_reaction_asked_for_is_a_problem() {
        let mut opened = Opened::sent(
            react("HEART"),
            ADD,
            serde_json::json!({"c": "C1", "r": "HEART"}),
        );
        opened.answer(200, "{}");
        let generation = opened.asked().generation;
        assert!(opened.state.store_acted(
            opened.token,
            generation,
            "github",
            Acted::Reactions(Vec::new())
        ));
        assert!(
            opened.state.act_problems()[0]
                .why
                .contains("still not there")
        );
    }

    #[test]
    fn a_reaction_taken_back_no_longer_names_who_took_it_back() {
        let hearts = |mine: bool, names: &[&str]| Reaction {
            key: "HEART".to_owned(),
            count: if mine { 2 } else { 1 },
            mine,
            names: names.iter().map(|&name| name.to_owned()).collect(),
        };
        let mut opened = with_review();
        let thread = ThreadId::new("github", "1001");
        if let Some(ForgeThreads::Loaded(set)) = opened.state.threads.as_mut() {
            set.thread_mut(&thread)
                .and_then(|thread| thread.comment_mut("1001"))
                .unwrap()
                .set_reactions(vec![hearts(true, &["ada", "grace"])]);
        }
        let ForgeAct::React {
            thread,
            comment,
            key,
            ..
        } = react("HEART")
        else {
            unreachable!()
        };
        let act = ForgeAct::React {
            thread,
            comment,
            key,
            add: false,
        };
        opened.state.begin_act(act).unwrap();
        opened
            .prepare(
                &ADD.replace("addReaction", "removeReaction"),
                serde_json::json!({"c": "C1", "r": "HEART"}),
            )
            .unwrap();
        opened.answer(200, "{}");
        let generation = opened.asked().generation;
        opened.state.store_acted(
            opened.token,
            generation,
            "github",
            Acted::Reactions(vec![hearts(false, &[])]),
        );
        let Some(ForgeThreads::Loaded(set)) = opened.state.threads() else {
            panic!("loaded");
        };
        assert_eq!(set.threads()[0].root().reactions(), [hearts(false, &[])]);
        assert!(opened.state.act_problems().is_empty());
    }

    #[test]
    fn a_change_with_no_answer_is_not_known_and_the_threads_are_read_again_in_place() {
        let mut opened = Opened::sent_resolve();
        let send = opened.state.take_pending_act().unwrap();
        assert!(opened.state.finish_act(
            send.generation,
            Err(exchange::NoAnswer("the request timed out".to_owned()))
        ));
        let why = opened.state.act_problems()[0].why.clone();
        assert!(
            why.contains("not known") && why.contains("timed out"),
            "{why}"
        );
        assert!(!opened.resolved(), "still on show, and still as last read");
        assert!(opened.rereads());
    }

    #[test]
    fn changes_are_made_one_at_a_time_and_a_second_click_adds_nothing() {
        let mut opened = connected();
        for act in [react("HEART"), react("EYES"), react("HEART")] {
            opened.state.begin_act(act).unwrap();
        }
        assert_eq!(opened.state.pending_acts(), [react("HEART"), react("EYES")]);
        opened
            .prepare(ADD, serde_json::json!({"c": "C1", "r": "HEART"}))
            .unwrap();
        opened.answer(200, "{}");
        let generation = opened.asked().generation;
        opened.state.store_acted(
            opened.token,
            generation,
            "github",
            Acted::Reactions(vec![Reaction {
                key: "HEART".to_owned(),
                count: 1,
                mine: true,
                names: Vec::new(),
            }]),
        );
        let Some(ForgeThreads::Loaded(set)) = opened.state.threads() else {
            panic!("loaded");
        };
        assert!(set.threads()[0].root().reactions()[0].mine);
        assert_eq!(opened.state.pending_acts(), [react("EYES")]);
        opened
            .prepare(ADD, serde_json::json!({"c": "C1", "r": "EYES"}))
            .expect("the next one is asked for");
    }

    #[test]
    fn a_change_needs_a_provider_that_takes_it_an_account_and_a_known_thread() {
        let mut no_account = opened(ALL.to_vec());
        assert_eq!(
            no_account.state.begin_act(resolve(true)),
            Err(ReplyRefusal::AccountRequired)
        );
        let mut reads = opened(vec![ForgeCapability::Open, ForgeCapability::Threads]);
        reads.state.connect_account("github", "ghp_token").unwrap();
        assert!(reads.state.begin_act(resolve(true)).is_err());
        assert!(reads.state.begin_act(react("HEART")).is_err());

        let mut opened = connected();
        assert!(
            opened.state.begin_act(react("ROCKET")).is_err(),
            "a reaction the provider did not name"
        );
        opened.state.threads = Some(ForgeThreads::Loading);
        assert!(opened.state.begin_act(resolve(true)).is_err());
        assert!(opened.state.pending_acts().is_empty());
    }
}
