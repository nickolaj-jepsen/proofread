use proofread_comparison::Side;
use proofread_review::{FindingId, Submission, SubmittedPlace, Verdict, lines_words};

pub(crate) fn event_of(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Comment => "COMMENT",
        Verdict::Approve => "APPROVE",
        Verdict::RequestChanges => "REQUEST_CHANGES",
    }
}

fn verdict_of(event: &str) -> Option<Verdict> {
    Verdict::ALL
        .into_iter()
        .find(|verdict| event_of(*verdict) == event)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenComment {
    finding: FindingId,
    path: String,
    side: Side,
    first: usize,
    line: usize,
    body: String,
    moved_from: Option<usize>,
}

impl WrittenComment {
    pub fn finding(&self) -> &FindingId {
        &self.finding
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn side(&self) -> Side {
        self.side
    }

    /// The first of a run of lines, or [`Self::line`] itself.
    pub fn first(&self) -> usize {
        self.first
    }

    pub fn line(&self) -> usize {
        self.line
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn moved_from(&self) -> Option<usize> {
        self.moved_from
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewWrite {
    commit_id: String,
    verdict: Verdict,
    body: String,
    comments: Vec<WrittenComment>,
}

impl ReviewWrite {
    pub fn commit_id(&self) -> &str {
        &self.commit_id
    }

    pub fn verdict(&self) -> Verdict {
        self.verdict
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn comments(&self) -> &[WrittenComment] {
        &self.comments
    }

    pub(crate) fn read(body: &serde_json::Value, submission: &Submission) -> Result<Self, String> {
        let fields = body
            .as_object()
            .ok_or_else(|| "the prepared review is not an object".to_owned())?;
        if let Some(extra) = fields
            .keys()
            .find(|key| !matches!(key.as_str(), "commit_id" | "event" | "body" | "comments"))
        {
            return Err(format!(
                "the prepared review carries `{extra}`, which a review request does not"
            ));
        }
        let commit_id = fields
            .get("commit_id")
            .and_then(|value| value.as_str())
            .ok_or_else(|| "the prepared review names no commit_id".to_owned())?;
        if commit_id != submission.head() {
            return Err(format!(
                "the prepared review is attached to {commit_id}, not to the head {} the review is \
                 pinned to",
                submission.head()
            ));
        }
        let event = fields
            .get("event")
            .and_then(|value| value.as_str())
            .ok_or_else(|| "the prepared review names no event".to_owned())?;
        let verdict = verdict_of(event)
            .ok_or_else(|| format!("the prepared review's event `{event}` is not a verdict"))?;
        if verdict != submission.verdict() {
            return Err(format!(
                "the prepared review's event is {event}, not the {} verdict that was chosen",
                submission.verdict().words()
            ));
        }
        let review_body = match fields.get("body") {
            None | Some(serde_json::Value::Null) => "",
            Some(serde_json::Value::String(text)) => text.as_str(),
            Some(_) => return Err("the prepared review's body is not text".to_owned()),
        };
        let raw_comments = match fields.get("comments") {
            None | Some(serde_json::Value::Null) => &[][..],
            Some(serde_json::Value::Array(items)) => items.as_slice(),
            Some(_) => return Err("the prepared review's comments are not a list".to_owned()),
        };
        let mut unmatched: Vec<(String, Side, usize, usize, String)> = Vec::new();
        for (index, raw) in raw_comments.iter().enumerate() {
            let at = format!("comment {}", index + 1);
            let fields = raw
                .as_object()
                .ok_or_else(|| format!("{at} of the prepared review is not an object"))?;
            if let Some(extra) = fields.keys().find(|key| {
                !matches!(
                    key.as_str(),
                    "path" | "start_line" | "start_side" | "line" | "side" | "body"
                )
            }) {
                return Err(format!(
                    "{at} of the prepared review carries `{extra}`, which a comment does not"
                ));
            }
            let path = fields
                .get("path")
                .and_then(|value| value.as_str())
                .ok_or_else(|| format!("{at} of the prepared review names no path"))?;
            let line = fields
                .get("line")
                .and_then(|value| value.as_u64())
                .filter(|line| *line >= 1)
                .ok_or_else(|| format!("{at} of the prepared review names no line"))?;
            let side = match fields.get("side").and_then(|value| value.as_str()) {
                Some("LEFT") => Side::Original,
                Some("RIGHT") => Side::Modified,
                _ => return Err(format!("{at} of the prepared review names no side")),
            };
            let first = match (fields.get("start_line"), fields.get("start_side")) {
                (None, None) => line,
                (Some(start), start_side) => start
                    .as_u64()
                    .filter(|start| (1..line).contains(start))
                    .filter(|_| start_side.is_none() || start_side == fields.get("side"))
                    .ok_or_else(|| {
                        format!("{at} of the prepared review starts at no line above its last")
                    })?,
                (None, Some(_)) => {
                    return Err(format!(
                        "{at} of the prepared review names a side to start on and no line"
                    ));
                }
            };
            let words = fields
                .get("body")
                .and_then(|value| value.as_str())
                .ok_or_else(|| format!("{at} of the prepared review has no text"))?;
            unmatched.push((
                path.to_owned(),
                side,
                first as usize,
                line as usize,
                words.to_owned(),
            ));
        }

        let mut comments = Vec::new();
        let mut general: Vec<&str> = Vec::new();
        if !submission.summary().is_empty() {
            general.push(submission.summary());
        }
        for found in submission.findings() {
            match found.place() {
                SubmittedPlace::Comparison => general.push(found.text()),
                SubmittedPlace::File { path } => {
                    if !review_body.contains(path.as_str()) {
                        return Err(format!(
                            "the prepared review's body does not name the file {path}"
                        ));
                    }
                    general.push(found.text());
                }
                SubmittedPlace::Line {
                    path,
                    side,
                    first,
                    line,
                    moved_from,
                } => {
                    let Some(at) = unmatched.iter().position(|(p, s, f, l, words)| {
                        p == path && s == side && f == first && l == line && words == found.text()
                    }) else {
                        return Err(format!(
                            "the prepared review does not carry the finding on {} of {path} \
                             unchanged",
                            lines_words(*first, *line)
                        ));
                    };
                    let (path, side, first, line, body) = unmatched.remove(at);
                    comments.push(WrittenComment {
                        finding: found.id().clone(),
                        path,
                        side,
                        first,
                        line,
                        body,
                        moved_from: *moved_from,
                    });
                }
            }
        }
        if let Some((path, _, first, line, _)) = unmatched.first() {
            return Err(format!(
                "the prepared review carries a comment on {} of {path} that no selected finding \
                 wrote",
                lines_words(*first, *line)
            ));
        }
        for text in general {
            if !review_body.contains(text) {
                return Err(
                    "the prepared review's body does not carry the summary and the general \
                     findings unchanged"
                        .to_owned(),
                );
            }
        }
        Ok(Self {
            commit_id: commit_id.to_owned(),
            verdict,
            body: review_body.to_owned(),
            comments,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{Operation, Request, Value};
    use crate::write::{MAX_SUBMISSION_WRITE_BYTES, PreparedWrite, translate_write};
    use proofread_review::{
        ChangedFile, Comparison, ComparisonContext, ComparisonId, Content, Destination, FileId,
        FileSide, FindingTarget, ReviewDraft, ReviewId, ReviewSourceId, Snapshot, SnapshotId,
    };

    const BASE: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
    const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
    const NEWER: &str = "1234567890abcdef1234567890abcdef12345678";
    const PATH: &str = "/repos/octo/proofread/pulls/12/reviews";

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

    fn data(value: &serde_json::Value) -> Value {
        match value {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(flag) => Value::Boolean(*flag),
            serde_json::Value::Number(number) => Value::Number(number.as_f64().unwrap()),
            serde_json::Value::String(text) => Value::String(text.clone()),
            serde_json::Value::Array(items) => Value::Array(items.iter().map(data).collect()),
            serde_json::Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(name, value)| (name.clone(), data(value)))
                    .collect(),
            ),
        }
    }

    fn written(body: serde_json::Value) -> Value {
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

    fn translate(submission: &Submission, answer: &Value) -> Result<PreparedWrite, String> {
        translate_write(
            answer,
            &Request {
                generation: 9,
                provider: "github",
                operation: Operation::Submit { submission },
            },
        )
    }

    fn prepared(
        select: &[usize],
        verdict: Verdict,
        summary: &str,
    ) -> Result<PreparedWrite, String> {
        let submission = submission(select, verdict, summary);
        translate(&submission, &written(good_body(select, verdict, summary)))
    }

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
            "event": event_of(verdict),
        });
        if !parts.is_empty() {
            body["body"] = parts.join("\n\n").into();
        }
        if !comments.is_empty() {
            body["comments"] = comments.into();
        }
        body
    }

    fn refused(select: &[usize], mutate: impl FnOnce(&mut serde_json::Value)) -> String {
        let submission = submission(select, Verdict::Comment, "Summary.");
        let mut body = good_body(select, Verdict::Comment, "Summary.");
        mutate(&mut body);
        match translate(&submission, &written(body)) {
            Err(problem) => problem,
            Ok(write) => panic!("accepted: {write:?}"),
        }
    }

    #[test]
    fn a_prepared_review_is_read_back_from_the_request_that_would_be_sent() {
        let write = prepared(&[0, 1, 2, 3], Verdict::RequestChanges, "Two things.").unwrap();
        let review = write.review().expect("read back");
        assert_eq!(review.commit_id, HEAD);
        assert_eq!(review.verdict, Verdict::RequestChanges);
        assert!(
            review
                .body
                .starts_with("Two things.\n\nOn the whole: split this.")
        );
        assert!(
            review
                .body
                .contains("On the file `src/lib.rs`:\nThis file needs a header.")
        );
        assert_eq!(review.comments.len(), 2);
        assert_eq!(
            (
                review.comments[0].side,
                review.comments[0].line,
                review.comments[0].body.as_str()
            ),
            (Side::Modified, 2, "Why TWO here?")
        );
        assert_eq!(review.comments[1].side, Side::Original);
        assert_eq!(write.path(), PATH);
    }

    #[test]
    fn a_review_with_no_findings_is_just_a_verdict() {
        let approve = prepared(&[], Verdict::Approve, "")
            .unwrap()
            .review()
            .cloned()
            .unwrap();
        assert_eq!((approve.body.as_str(), approve.comments.len()), ("", 0));
        let summary = prepared(&[], Verdict::Comment, "Fine by me.")
            .unwrap()
            .review()
            .cloned()
            .unwrap();
        assert_eq!(summary.body, "Fine by me.");
    }

    #[test]
    fn a_provider_cannot_add_change_or_drop_what_the_reviewer_selected() {
        let all = [0, 1, 2, 3];
        for (name, mutate) in [
            (
                "another commit",
                Box::new(|body: &mut serde_json::Value| body["commit_id"] = NEWER.into())
                    as Box<dyn FnOnce(&mut serde_json::Value)>,
            ),
            (
                "another verdict",
                Box::new(|body| body["event"] = "APPROVE".into()),
            ),
            (
                "an unknown event",
                Box::new(|body| body["event"] = "DISMISS".into()),
            ),
            (
                "an extra field",
                Box::new(|body| body["draft"] = true.into()),
            ),
            (
                "an unselected comment",
                Box::new(|body| {
                    body["comments"].as_array_mut().unwrap().push(serde_json::json!({
                        "path": "src/lib.rs", "line": 1, "side": "RIGHT", "body": "I never wrote this",
                    }));
                }),
            ),
            (
                "a comment moved to another line",
                Box::new(|body| body["comments"][0]["line"] = 1.into()),
            ),
            (
                "a comment moved to the other side",
                Box::new(|body| body["comments"][0]["side"] = "LEFT".into()),
            ),
            (
                "a comment moved to another file",
                Box::new(|body| body["comments"][0]["path"] = "src/other.rs".into()),
            ),
            (
                "a reworded comment",
                Box::new(|body| body["comments"][0]["body"] = "Why TWO here??".into()),
            ),
            (
                "a dropped comment",
                Box::new(|body| {
                    body["comments"].as_array_mut().unwrap().pop();
                }),
            ),
            (
                "a comment with an extra field",
                Box::new(|body| body["comments"][0]["position"] = 4.into()),
            ),
            (
                "a body that lost the summary",
                Box::new(|body| {
                    body["body"] = "On the whole: split this.\n\nOn the file `src/lib.rs`:\nThis file needs a header.".into();
                }),
            ),
            (
                "a body that forgot the file",
                Box::new(|body| {
                    body["body"] =
                        "Summary.\n\nOn the whole: split this.\n\nThis file needs a header.".into()
                }),
            ),
            (
                "a body that is not text",
                Box::new(|body| body["body"] = 7.into()),
            ),
        ] {
            let problem = refused(&all, mutate);
            assert!(
                problem.contains("prepared review"),
                "{name} is refused: {problem}"
            );
        }
        let problem = refused(&all, |body| {
            let comments = body["comments"].as_array_mut().unwrap();
            comments[0]["side"] = "LEFT".into();
            comments[1]["side"] = "RIGHT".into();
        });
        assert!(problem.contains("does not carry the finding"), "{problem}");
    }

    #[test]
    fn a_comment_covers_exactly_the_lines_of_its_finding() {
        let comparison = comparison();
        let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        draft
            .add(
                "Both of these.",
                ComparisonContext::new(&comparison, BASE, HEAD),
                FindingTarget::lines(
                    &comparison,
                    &FileId::new("src/lib.rs"),
                    Side::Modified,
                    2..=3,
                )
                .unwrap(),
            )
            .unwrap();
        let submission = Submission::of_draft(
            &draft,
            Destination::Forge,
            &proofread_review::Delivered::none(),
            Verdict::Comment,
            BASE,
            HEAD,
        )
        .unwrap();
        let prepared = |change: serde_json::Value| {
            let mut comment = serde_json::json!({
                "path": "src/lib.rs", "start_line": 2, "start_side": "RIGHT",
                "line": 3, "side": "RIGHT", "body": "Both of these.",
            });
            for (name, value) in change.as_object().unwrap() {
                match value {
                    serde_json::Value::Null => comment.as_object_mut().unwrap().remove(name),
                    value => comment
                        .as_object_mut()
                        .unwrap()
                        .insert(name.clone(), value.clone()),
                };
            }
            translate(
                &submission,
                &written(serde_json::json!({
                    "commit_id": HEAD, "event": "COMMENT", "comments": [comment],
                })),
            )
        };
        let write = prepared(serde_json::json!({})).unwrap();
        let comment = &write.review().unwrap().comments()[0];
        assert_eq!((comment.first(), comment.line()), (2, 3));
        assert!(prepared(serde_json::json!({"start_side": null})).is_ok());
        for change in [
            serde_json::json!({"start_line": null, "start_side": null}),
            serde_json::json!({"start_line": null}),
            serde_json::json!({"start_line": 1}),
            serde_json::json!({"start_line": 3}),
            serde_json::json!({"start_line": "2"}),
            serde_json::json!({"start_side": "LEFT"}),
        ] {
            let problem = prepared(change.clone()).unwrap_err();
            assert!(problem.contains("prepared review"), "{change}: {problem}");
        }
    }

    #[test]
    fn a_write_that_is_not_a_bounded_post_is_refused_for_a_submission_too() {
        let submission = submission(&[0], Verdict::Comment, "");
        let body = good_body(&[0], Verdict::Comment, "");
        let mut huge = body.clone();
        huge["body"] = "x".repeat(MAX_SUBMISSION_WRITE_BYTES).into();
        let write = |value: serde_json::Value, method: &str| {
            let mut answer = written(value);
            if let Value::Object(fields) = &mut answer {
                for (name, field) in fields.iter_mut() {
                    if name == "write"
                        && let Value::Object(write) = field
                    {
                        for (name, field) in write.iter_mut() {
                            if name == "method" {
                                *field = Value::String(method.to_owned());
                            }
                        }
                    }
                }
            }
            translate(&submission, &answer)
        };
        assert!(write(body.clone(), "POST").is_ok());
        assert!(write(body.clone(), "PUT").is_err(), "another method");
        assert!(write(huge, "POST").is_err(), "an unbounded body");
    }
}
