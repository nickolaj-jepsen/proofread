//! Any answer a forge provider gives, read by its schema.
//!
//! The host converts the runtime's answer to plain data once, at its edge, and
//! hands it here with the request it must answer; the answer's `schema` says
//! which family reads it, and each family checks the rest.

use proofread_review::ReviewSet;
use proofread_review_discussion::{ThreadComment, ThreadSet};

use crate::branch_pull::{BRANCH_PULL_SCHEMA, BranchPull, translate_branch_pull};
use crate::comment::{COMMENT_SCHEMA, translate_comment};
use crate::commits::{COMMITS_SCHEMA, CommitList, translate_commits};
use crate::failure::{FAILURE_SCHEMA, ForgeFailure, translate_failure};
use crate::fetch::{FETCH_SCHEMA, ProviderRequest, ProviderResponse, translate_fetch};
use crate::reviews::{REVIEWS_SCHEMA, translate_reviews};
use crate::revisions::{ForgeRevisions, REVISIONS_SCHEMA, translate_revisions};
use crate::submitted::{CreatedReview, SUBMITTED_SCHEMA, translate_submitted};
use crate::threads::{THREADS_SCHEMA, translate_threads};
use crate::value::{Request, Value, as_object, as_string, field};
use crate::waiting::{WAITING_SCHEMA, WaitingList, translate_waiting};
use crate::write::{PreparedWrite, WRITE_SCHEMA, translate_write};

/// What a provider's answer means.
#[derive(Debug)]
pub enum Answer {
    /// The reviews of a source, or the one review a link opens.
    Reviews(ReviewSet),
    /// Requests the host must make before the provider can answer.
    Fetch(Vec<ProviderRequest>),
    /// Why the provider cannot supply what it was asked for.
    Failure(ForgeFailure),
    /// The discussion of an opened review.
    Threads(ThreadSet),
    /// One write the provider prepared, for the reviewer to confirm.
    Prepared(PreparedWrite),
    /// The comment the forge created from an accepted reply.
    Comment(ThreadComment),
    /// Where an opened review is now.
    Revisions(ForgeRevisions),
    /// The commits of an opened review.
    Commits(CommitList),
    /// The reviews waiting for the reviewer in one repository.
    Waiting(WaitingList),
    /// The open pull request of one branch.
    BranchPull(BranchPull),
    /// The review the forge created from an accepted submission.
    Submitted(CreatedReview),
}

/// Reads what a provider answered to `request`: reviews, a request for the
/// host to make some requests, the reason it cannot supply a review, or one of
/// the other families, by the answer's `schema`.
///
/// A review set is read as the source titled `title`, and its sides may refer
/// to the `responses` the host fetched for this request.
pub fn translate_answer(
    value: &Value,
    request: &Request,
    title: &str,
    responses: &[ProviderResponse],
) -> Result<Answer, String> {
    let fields = as_object(value, "the answer")?;
    let schema = as_string(field(fields, "schema", "the answer")?, "schema")?;
    match schema {
        REVIEWS_SCHEMA => translate_reviews(value, request, title, responses).map(Answer::Reviews),
        FETCH_SCHEMA => translate_fetch(value, request).map(Answer::Fetch),
        THREADS_SCHEMA => translate_threads(value, request).map(Answer::Threads),
        WRITE_SCHEMA => translate_write(value, request).map(Answer::Prepared),
        COMMENT_SCHEMA => translate_comment(value, request).map(Answer::Comment),
        REVISIONS_SCHEMA => translate_revisions(value, request).map(Answer::Revisions),
        COMMITS_SCHEMA => translate_commits(value, request).map(Answer::Commits),
        WAITING_SCHEMA => translate_waiting(value, request).map(Answer::Waiting),
        BRANCH_PULL_SCHEMA => translate_branch_pull(value, request).map(Answer::BranchPull),
        SUBMITTED_SCHEMA => translate_submitted(value, request).map(Answer::Submitted),
        FAILURE_SCHEMA => translate_failure(value, request).map(Answer::Failure),
        other => Err(format!(
            "the answer schema is `{other}`, expected `{REVIEWS_SCHEMA}`, `{FETCH_SCHEMA}`, \
             `{FAILURE_SCHEMA}`, `{THREADS_SCHEMA}`, `{WRITE_SCHEMA}`, `{COMMENT_SCHEMA}`, \
             `{REVISIONS_SCHEMA}`, `{COMMITS_SCHEMA}`, `{WAITING_SCHEMA}`, `{BRANCH_PULL_SCHEMA}` or \
             `{SUBMITTED_SCHEMA}`"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failure::ForgeFailureKind;
    use crate::value::Operation;

    /// A request to open a pull request of the GitHub provider.
    const REQUEST: Request = Request {
        generation: 1,
        provider: "github",
        operation: Operation::Other,
    };

    fn object(fields: Vec<(&str, Value)>) -> Value {
        Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn array(values: Vec<Value>) -> Value {
        Value::Array(values)
    }

    fn string(value: &str) -> Value {
        Value::String(value.to_owned())
    }

    fn number(value: f64) -> Value {
        Value::Number(value)
    }

    #[test]
    fn answers_are_reviews_a_fetch_or_a_typed_failure_for_the_current_request() {
        let request = REQUEST;
        let fetch = object(vec![
            ("schema", string(FETCH_SCHEMA)),
            ("request", number(request.generation as f64)),
            ("provider", string("github")),
            (
                "requests",
                array(vec![object(vec![
                    ("id", string("pull")),
                    ("path", string("/repos/octo/proofread/pulls/12")),
                ])]),
            ),
        ]);
        assert!(matches!(
            translate_answer(&fetch, &request, "GitHub", &[]),
            Ok(Answer::Fetch(requests)) if requests.len() == 1
        ));

        let failure = |kind: &str, generation: f64| {
            object(vec![
                ("schema", string(FAILURE_SCHEMA)),
                ("request", number(generation)),
                ("provider", string("github")),
                ("kind", string(kind)),
                ("message", string("GitHub needs an account.")),
            ])
        };
        let current = request.generation as f64;
        for (kind, expected) in [
            ("account-required", ForgeFailureKind::AccountRequired),
            ("account-rejected", ForgeFailureKind::AccountRejected),
            ("not-found", ForgeFailureKind::NotFound),
            ("unavailable", ForgeFailureKind::Unreachable),
            ("failed", ForgeFailureKind::Other),
        ] {
            match translate_answer(&failure(kind, current), &request, "GitHub", &[]) {
                Ok(Answer::Failure(failure)) => assert_eq!(failure.kind(), expected),
                _ => panic!("{kind} is a failure kind"),
            }
        }
        assert!(translate_answer(&failure("bogus", current), &request, "GitHub", &[]).is_err());
        assert!(
            translate_answer(&failure("not-found", current + 1.), &request, "GitHub", &[])
                .unwrap_err()
                .contains("generation"),
            "an answer for another generation is refused"
        );
    }

    #[test]
    fn an_answer_of_a_schema_no_family_reads_names_every_schema_that_is_read() {
        let old = object(vec![
            ("schema", string("proofread.forge-reviews/1")),
            ("request", number(1.)),
            ("provider", string("github")),
            ("reviews", array(vec![])),
        ]);
        let error = translate_answer(&old, &REQUEST, "GitHub", &[]).expect_err("refused");
        assert_eq!(
            error,
            "the answer schema is `proofread.forge-reviews/1`, expected \
             `proofread.forge-reviews/2`, `proofread.forge-fetch/1`, \
             `proofread.forge-failure/1`, `proofread.forge-threads/1`, \
             `proofread.forge-write/1`, `proofread.forge-comment/1`, \
             `proofread.forge-revisions/1`, `proofread.forge-commits/1`, \
             `proofread.forge-waiting/1`, `proofread.forge-branch-pull/1` or \
             `proofread.forge-submitted/1`"
        );
    }
}
