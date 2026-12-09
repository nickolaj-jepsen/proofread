//! Listing the commits of an opened review.
//!
//! **`commits`** is one more read-only provider operation on the same contract
//! as `threads`: the provider cannot reach the network and never sees an
//! account token. It answers with fetches (the host makes them, with the account
//! when there is one) and finally with `proofread.forge-commits/1`.
//!
//! The operation names the revisions the review is pinned to
//! (`pinned: {base, head}`), so the list describes the commits of *those*
//! revisions: a review whose head moved on is still listed as it was read, and
//! the list is read again only when the review is updated to newer ones.
//!
//! # Wire shape
//!
//! `proofread.forge-commits/1`:
//! `{schema, request, provider, commits: [row], truncated, total?}`, ordered
//! oldest to newest, where a commit is the row
//! `[id, parents, subject, message, author, authored_at, url]`. `id` and each of
//! `parents` are the forge's full commit ids; `subject` is the first line of
//! `message`, which is the whole message; `authored_at` is the forge's own time
//! text; `url` is a web link or `null`. A row, not an object per commit, because
//! the script runtime returns at most 4096 values and 1024 object keys in one
//! answer, which seven keys a commit would spend on 146 commits. `truncated`
//! says the provider's list was cut off by a bound of its own (it did not read
//! every page), and `total`, when the provider knows it, is how many commits the
//! review has. A provider that cut its list off lists the *oldest* commits it
//! read, in order, so the list is a prefix of the review's history.

use super::discussion::{Job, Slot, body_text, flag};
use super::*;

/// The schema of a provider's answer with the commits of a review.
pub(crate) const COMMITS_SCHEMA: &str = "proofread.forge-commits/1";

/// The most commits one answer may carry.
pub const MAX_COMMITS: usize = 300;

const MAX_PARENTS: usize = 8;
const MAX_SUBJECT: usize = 300;
const MAX_COMMIT_NAME: usize = 100;
const MAX_COMMIT_TIME: usize = 40;
const MAX_COMMIT_URL: usize = 300;
/// The most characters of messages one answer may carry in all.
const MAX_MESSAGES_TOTAL: usize = 400_000;

/// One commit of a review, as its provider described it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeCommit {
    id: String,
    parents: Vec<String>,
    subject: String,
    message: String,
    author: String,
    authored_at: String,
    url: Option<String>,
}

impl ForgeCommit {
    /// The commit's full id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The first seven characters of the id, for a row.
    pub fn short_id(&self) -> String {
        self.id.chars().take(7).collect()
    }

    /// The full ids of the commit's parents.
    pub fn parents(&self) -> &[String] {
        &self.parents
    }

    /// The first line of the message.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// The whole message, exactly as written.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The author's name.
    pub fn author(&self) -> &str {
        &self.author
    }

    /// When the commit was authored, as the provider wrote it.
    pub fn authored_at(&self) -> &str {
        &self.authored_at
    }

    /// A web link to the commit, when the provider gave one.
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

/// The commits a provider listed for a review, oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitList {
    commits: Vec<ForgeCommit>,
    truncated: bool,
    total: Option<u64>,
}

impl CommitList {
    /// The commits, oldest first.
    pub fn commits(&self) -> &[ForgeCommit] {
        &self.commits
    }

    /// Whether the provider cut its list off at a bound of its own.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// How many commits the review has, when the provider said.
    pub fn total(&self) -> Option<u64> {
        self.total
    }
}

/// The commits of the opened review, as far as they are known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeCommits {
    /// The provider does not list commits, so nothing is known.
    Unsupported,
    /// The commits are being fetched.
    Loading,
    /// The commits as listed, at the revisions the review is pinned to.
    Loaded(CommitList),
    /// The commits could not be listed, and why.
    Failed(ForgeFailure),
}

/// A non-empty single line of printable text.
fn one_line(value: &Value, name: &str, at: &str, max: usize) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} {name} must be a non-empty, at most {max}-character printable line"
        ));
    }
    Ok(value.to_owned())
}

/// Reads a provider's commits answer.
pub(crate) fn read_commits(value: &Value, request: &ForgeRequest) -> Result<Answer, String> {
    let at = "the commits";
    let fields = as_object(value, at)?;
    only(
        fields,
        &[
            "schema",
            "request",
            "provider",
            "commits",
            "truncated",
            "total",
        ],
        at,
    )?;
    echo(fields, request, at)?;
    if !matches!(request.operation, ForgeOperation::Commits { .. }) {
        return Err("a commit list answers only a request for the commits".to_owned());
    }
    let items = as_array(field(fields, "commits", at)?, "commits")?;
    if items.len() > MAX_COMMITS {
        return Err(format!(
            "the commits carry {} commits; at most {MAX_COMMITS} are accepted",
            items.len()
        ));
    }
    let mut messages_left = MAX_MESSAGES_TOTAL;
    let mut commits: Vec<ForgeCommit> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("commit {index}");
        let Value::Array(cells) = item else {
            return Err(format!(
                "{at} must be a row of seven values, got {}",
                describe(item)
            ));
        };
        let [id, parents, subject, message, author, authored_at, url] = cells.as_slice() else {
            return Err(format!(
                "{at} must be a row of seven values (id, parents, subject, message, author, \
                 authored_at, url); got {}",
                cells.len()
            ));
        };
        let id = identity(id, "id", &at, MAX_REVISION_ID)?;
        if commits.iter().any(|commit| commit.id == id) {
            return Err(format!("{at} repeats the commit `{id}`"));
        }
        let parents = as_array(parents, &format!("{at} parents"))?;
        if parents.len() > MAX_PARENTS {
            return Err(format!(
                "{at} carries {} parents; at most {MAX_PARENTS} are accepted",
                parents.len()
            ));
        }
        let parents = parents
            .iter()
            .map(|parent| identity(parent, "parent", &at, MAX_REVISION_ID))
            .collect::<Result<Vec<_>, _>>()?;
        let message = body_text(message, &format!("{at} message"))?;
        messages_left = messages_left
            .checked_sub(message.chars().count())
            .ok_or_else(|| {
                format!("the commits carry more than {MAX_MESSAGES_TOTAL} characters of messages")
            })?;
        let url = match url {
            Value::Null => None,
            value => {
                let url = as_string(value, &format!("{at} url"))?;
                if url.chars().count() > MAX_COMMIT_URL
                    || url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
                {
                    return Err(format!("{at} url must be a plain address"));
                }
                Some(url.to_owned())
            }
        };
        commits.push(ForgeCommit {
            id,
            parents,
            subject: one_line(subject, "subject", &at, MAX_SUBJECT)?,
            message,
            author: one_line(author, "author", &at, MAX_COMMIT_NAME)?,
            authored_at: one_line(authored_at, "authored_at", &at, MAX_COMMIT_TIME)?,
            url,
        });
    }
    let truncated = flag(field(fields, "truncated", at)?, "truncated")?;
    let total = match optional(fields, "total") {
        None => None,
        Some(Value::Number(total))
            if total.is_finite()
                && total.fract() == 0.
                && *total >= commits.len() as f64
                && *total <= 10_000_000. =>
        {
            Some(*total as u64)
        }
        Some(other) => {
            return Err(format!(
                "`total` must be a whole number of at least {} commits, got {}",
                commits.len(),
                describe(other)
            ));
        }
    };
    Ok(Answer::Commits(CommitList {
        commits,
        truncated,
        total,
    }))
}

impl ForgeState {
    /// The commits of the opened review, when it is one a provider lists.
    pub(crate) fn commits(&self) -> Option<&ForgeCommits> {
        self.commits.as_ref()
    }

    pub(super) fn forget_commits(&mut self) {
        self.touch();
        self.commits = None;
        self.commits_job = None;
    }

    /// Starts reading the commits the first time the reviewer asks for them; a
    /// list already read, being read or refused is left as it is.
    pub(crate) fn ensure_commits(&mut self) -> bool {
        if self.commits.is_some() {
            return false;
        }
        self.request_commits()
    }

    /// The revisions the opened review is read at, when it names both.
    fn pinned_revisions(&self) -> Option<PinnedRevisions> {
        let review = self.reviews.as_ref()?.reviews().first()?;
        let id = |role: &str| {
            review
                .metadata()
                .revisions()
                .iter()
                .find(|revision| revision.role().eq_ignore_ascii_case(role))
                .map(|revision| revision.revision().id().to_owned())
        };
        PinnedRevisions::new(&id("Base")?, &id("Head")?)
    }

    /// Reads the commits of the opened review again, at the revisions it is
    /// pinned to. Whatever an earlier read is still doing is abandoned.
    pub(crate) fn request_commits(&mut self) -> bool {
        self.touch();
        let Some((provider, url)) = self.opened_url() else {
            return false;
        };
        let pinned = self.pinned_revisions();
        let Some(declared) = self.provider(&provider) else {
            return false;
        };
        if !declared.supports(ForgeCapability::Commits) {
            self.commits = Some(ForgeCommits::Unsupported);
            return false;
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.commits = Some(ForgeCommits::Loading);
        self.commits_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Commits { url, pinned },
            },
            Vec::new(),
        ));
        true
    }

    /// Stores the commits a provider answered, if they still answer the
    /// current read.
    pub(crate) fn store_commits(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        list: CommitList,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Commits) {
            return false;
        }
        self.touch();
        if let Some(job) = self.commits_job.as_mut() {
            job.answered = true;
        }
        self.commits = Some(ForgeCommits::Loaded(list));
        true
    }
}

/// [`read_commits`] of the runtime's `value`, converted as
/// [`translate_answer`] converts it.
#[cfg(test)]
fn translate_commits(value: &ComponentDataValue, request: &ForgeRequest) -> Result<Answer, String> {
    read_commits(&super::plain::plain(value)?, request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::AccountStore;
    use std::collections::BTreeMap;

    fn string(value: &str) -> ComponentDataValue {
        ComponentDataValue::String(value.to_owned())
    }

    fn number(value: f64) -> ComponentDataValue {
        ComponentDataValue::Number(value)
    }

    fn array(values: Vec<ComponentDataValue>) -> ComponentDataValue {
        ComponentDataValue::Array(values)
    }

    fn object(fields: Vec<(&str, ComponentDataValue)>) -> ComponentDataValue {
        ComponentDataValue::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn request() -> ForgeRequest {
        ForgeRequest {
            generation: 5,
            plugin: "dev.proofread.github".to_owned(),
            provider: "github".to_owned(),
            title: "GitHub".to_owned(),
            operation: ForgeOperation::Commits {
                url: "https://github.com/octo/proofread/pull/12".to_owned(),
                pinned: None,
            },
        }
    }

    fn id(index: usize) -> String {
        format!("{index:040x}")
    }

    fn row(index: usize) -> ComponentDataValue {
        array(vec![
            string(&id(index + 1)),
            array(vec![string(&id(index))]),
            string(&format!("Step {index}")),
            string(&format!("Step {index}\n\nWhy.")),
            string("Ada"),
            string("2026-03-04T10:00:00Z"),
            ComponentDataValue::Null,
        ])
    }

    fn answer(
        rows: Vec<ComponentDataValue>,
        extra: Vec<(&str, ComponentDataValue)>,
    ) -> ComponentDataValue {
        let mut fields = vec![
            ("schema", string(COMMITS_SCHEMA)),
            ("request", number(5.)),
            ("provider", string("github")),
            ("commits", array(rows)),
            ("truncated", ComponentDataValue::Boolean(false)),
        ];
        for (name, value) in extra {
            match fields.iter_mut().find(|(known, _)| *known == name) {
                Some(slot) => slot.1 = value,
                None => fields.push((name, value)),
            }
        }
        object(fields)
    }

    fn translated(value: &ComponentDataValue) -> Result<CommitList, String> {
        match translate_commits(value, &request())? {
            Answer::Commits(list) => Ok(list),
            other => panic!("not commits: {other:?}"),
        }
    }

    #[test]
    fn commits_arrive_oldest_first_with_their_full_ids_messages_and_a_cut_off_flag() {
        let list = translated(&answer(
            (0..3).map(row).collect(),
            vec![("total", number(3.))],
        ))
        .expect("a valid list");
        let commits = list.commits();
        assert_eq!(commits.len(), 3);
        assert_eq!(commits[0].id(), id(1));
        assert_eq!(commits[0].short_id(), "0000000");
        assert_eq!(commits[0].parents(), [id(0)]);
        assert_eq!(commits[0].subject(), "Step 0");
        assert_eq!(commits[0].message(), "Step 0\n\nWhy.");
        assert_eq!(commits[0].author(), "Ada");
        assert_eq!(commits[0].authored_at(), "2026-03-04T10:00:00Z");
        assert_eq!(commits[0].url(), None);
        assert!(!list.truncated());
        assert_eq!(list.total(), Some(3));

        let cut = translated(&answer(
            (0..2).map(row).collect(),
            vec![
                ("truncated", ComponentDataValue::Boolean(true)),
                ("total", number(9.)),
            ],
        ))
        .expect("a cut-off list");
        assert!(cut.truncated());
        assert_eq!(cut.total(), Some(9));
    }

    #[test]
    fn a_commit_list_that_breaks_the_contract_is_refused_with_its_place() {
        let refused = |value: ComponentDataValue, needle: &str| {
            let error = translated(&value).expect_err("refused");
            assert!(error.contains(needle), "{needle}: {error}");
        };
        // A row of another shape.
        refused(
            answer(vec![array(vec![string("x")])], vec![]),
            "row of seven",
        );
        refused(answer(vec![string("not a row")], vec![]), "row of seven");
        // A commit twice.
        refused(answer(vec![row(0), row(0)], vec![]), "repeats");
        // An id that is not an identity, a subject that is empty or has a
        // control character, a message with one.
        let with = |index: usize, value: ComponentDataValue| {
            let ComponentDataValue::Array(mut cells) = row(0) else {
                unreachable!()
            };
            cells[index] = value;
            answer(vec![array(cells)], vec![])
        };
        refused(with(0, string("not an id!")), "id");
        refused(with(2, string("")), "subject");
        refused(with(2, string("two\nlines")), "subject");
        refused(with(3, string("bell\u{7}")), "message");
        refused(with(4, string("")), "author");
        refused(with(5, string("")), "authored_at");
        refused(with(6, string("has space")), "url");
        refused(
            with(1, array((0..9).map(|n| string(&id(n))).collect())),
            "parents",
        );
        // Counts and flags.
        refused(
            answer((0..MAX_COMMITS + 1).map(row).collect(), vec![]),
            "at most",
        );
        refused(
            answer((0..3).map(row).collect(), vec![("total", number(2.))]),
            "total",
        );
        refused(
            answer(vec![row(0)], vec![("truncated", string("yes"))]),
            "truncated",
        );
        // An unknown field.
        refused(answer(vec![row(0)], vec![("extra", number(1.))]), "extra");
    }

    #[test]
    fn a_commit_list_is_bounded_in_rows_and_in_the_text_of_all_messages() {
        let at_the_bound = translated(&answer((0..MAX_COMMITS).map(row).collect(), vec![]));
        assert!(at_the_bound.is_ok(), "{at_the_bound:?}");
        let long = |index: usize| {
            let ComponentDataValue::Array(mut cells) = row(index) else {
                unreachable!()
            };
            cells[3] = string(&"x".repeat(8_000));
            array(cells)
        };
        let error = translated(&answer((0..60).map(long).collect(), vec![]))
            .expect_err("too much message text in all");
        assert!(error.contains("characters of messages"), "{error}");
    }

    #[test]
    fn a_commit_list_answers_only_a_request_for_commits() {
        let mut other = request();
        other.operation = ForgeOperation::Revisions {
            url: "https://github.com/octo/proofread/pull/12".to_owned(),
        };
        let error = translate_commits(&answer(vec![row(0)], vec![]), &other).expect_err("refused");
        assert!(error.contains("commits"), "{error}");
    }

    fn state_with(operations: Vec<ForgeCapability>) -> (ForgeState, u64) {
        let mut state = ForgeState::default();
        let directory = std::env::temp_dir().join(format!(
            "proofread-commits-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        state.configure(AccountStore::at(&directory), BTreeMap::new());
        state.begin_load("dev.proofread.github");
        let token = state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(operations),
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

    #[test]
    fn a_provider_that_does_not_declare_commits_is_never_asked_for_them() {
        let (mut state, token) = state_with(vec![ForgeCapability::Open]);
        assert!(
            state.commits().is_none(),
            "nothing is known before they are wanted"
        );
        assert!(!state.ensure_commits(), "nothing was started");
        assert_eq!(state.commits(), Some(&ForgeCommits::Unsupported));
        assert!(
            state.side_requests("github", token).is_empty(),
            "the provider has nothing to answer"
        );
        // Asking again, even to retry, still asks nothing.
        assert!(!state.request_commits());
        assert!(state.side_requests("github", token).is_empty());
    }
}
