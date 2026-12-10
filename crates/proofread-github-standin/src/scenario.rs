//! The one scenario the `proofread-github-standin` binary serves: pull request
//! [`NUMBER`] of [`OWNER`]/[`REPO`] with one thread on its diff, and two more
//! pull requests of the same repository waiting for the account's review.
//!
//! The repository is private: a read answers only with [`TOKEN`], a made-up
//! token that unlocks this stand-in and nothing else.

use crate::{Discussion, GitHub, Hidden, PrFile, PullRequest, ReviewComment, Waiting};

/// The owner of the scenario's repository.
pub const OWNER: &str = "octo";
/// The scenario's repository.
pub const REPO: &str = "proofread";
/// The pull request with a thread.
pub const NUMBER: u64 = 12;
/// The pull requests waiting for the account's review.
pub const WAITING: [u64; 2] = [13, 14];
/// The bearer token that unlocks the repository. It is made up: it is no
/// GitHub credential and unlocks nothing but this stand-in.
pub const TOKEN: &str = "fake-token-for-the-proofread-github-standin";

const BASE_SHA: &str = "1111111111111111111111111111111111111111";
const HEAD_SHA: &str = "2222222222222222222222222222222222222222";

const READER_BEFORE: &str = "\
/// Read one file of a review.
pub fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}
";

const READER_AFTER: &str = "\
/// Read one file of a review, following it when it was renamed.
pub fn read(path: &str, previous: Option<&str>) -> String {
    std::fs::read_to_string(path)
        .or_else(|_| std::fs::read_to_string(previous.unwrap_or(path)))
        .unwrap_or_default()
}
";

/// Pull request [`NUMBER`], and the two [`WAITING`], all open on `main`.
pub fn pull_requests() -> Vec<PullRequest> {
    let pull = |number: u64, title, head_ref, base_sha, head_sha, files| PullRequest {
        owner: OWNER,
        repo: REPO,
        number,
        title,
        body: Some("Served by the stand-in GitHub for a development session."),
        base_ref: "main",
        base_sha,
        head_ref,
        head_sha,
        merge_base_sha: base_sha,
        files,
    };
    vec![
        pull(
            NUMBER,
            "Follow a renamed file in the reader",
            "follow-renames",
            BASE_SHA,
            HEAD_SHA,
            vec![
                PrFile {
                    path: "src/reader.rs",
                    previous: None,
                    status: "modified",
                    old: Some(READER_BEFORE),
                    new: Some(READER_AFTER),
                },
                PrFile {
                    path: "docs/reader.md",
                    previous: None,
                    status: "added",
                    old: None,
                    new: Some("# The reader\n\nA renamed file keeps its history.\n"),
                },
            ],
        ),
        pull(
            WAITING[0],
            "Count reviewed lines per file",
            "count-lines",
            "3333333333333333333333333333333333333333",
            "4444444444444444444444444444444444444444",
            vec![PrFile {
                path: "src/coverage.rs",
                previous: None,
                status: "modified",
                old: Some("pub fn reviewed() -> usize {\n    0\n}\n"),
                new: Some(
                    "pub fn reviewed(lines: &[bool]) -> usize {\n    lines.iter().filter(|seen| **seen).count()\n}\n",
                ),
            }],
        ),
        pull(
            WAITING[1],
            "Keep the composer open on resize",
            "composer-resize",
            "5555555555555555555555555555555555555555",
            "6666666666666666666666666666666666666666",
            vec![PrFile {
                path: "src/composer.rs",
                previous: None,
                status: "modified",
                old: Some("pub fn on_resize(open: bool) -> bool {\n    false\n}\n"),
                new: Some("pub fn on_resize(open: bool) -> bool {\n    open\n}\n"),
            }],
        ),
    ]
}

/// The thread on pull request [`NUMBER`]: a question on the reader's new
/// line, and the author's answer.
pub fn discussion() -> Discussion {
    let comment = |id, in_reply_to, author, body, created_at| ReviewComment {
        id,
        in_reply_to,
        path: "src/reader.rs",
        line: Some(4),
        original_line: 4,
        side: "RIGHT",
        commit: HEAD_SHA,
        original_commit: HEAD_SHA,
        subject: "line",
        author,
        body,
        created_at,
    };
    Discussion {
        review_comments: vec![
            comment(
                1001,
                None,
                "hedy",
                "Should a missing previous path fall back to an empty text?",
                "2026-12-01T09:30:00Z",
            ),
            comment(
                1002,
                Some(1001),
                "ada",
                "Yes: a file that is gone on both sides reads as empty.",
                "2026-12-01T10:05:00Z",
            ),
        ],
        conversation: Vec::new(),
        reviews: Vec::new(),
    }
}

/// The pull requests waiting for the account's review, as the search lists
/// them.
pub fn waiting() -> Vec<Waiting> {
    vec![
        Waiting {
            number: WAITING[0],
            title: "Count reviewed lines per file",
            author: "hedy",
        },
        Waiting {
            number: WAITING[1],
            title: "Keep the composer open on resize",
            author: "linus",
        },
    ]
}

/// Serve the scenario on `127.0.0.1:port` (`0`: any free port), private
/// behind [`TOKEN`].
pub fn serve(port: u16) -> std::io::Result<GitHub> {
    Ok(
        GitHub::try_serving_at(&format!("127.0.0.1:{port}"), pull_requests())?
            .require_token(TOKEN, Hidden::AsNotFound)
            .with_discussion(OWNER, REPO, NUMBER, discussion())
            .with_waiting(OWNER, REPO, waiting()),
    )
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Send one GET and return the answer's status line and body.
    fn get(url: &str, path: &str, token: Option<&str>) -> (String, String) {
        let address = url.strip_prefix("http://").expect("an http URL");
        let mut stream = TcpStream::connect(address).expect("connect to the stand-in");
        let authorization = token
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {address}\r\n{authorization}Connection: close\r\n\r\n"
        )
        .expect("send the request");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("read the answer");
        let (head, body) = answer.split_once("\r\n\r\n").expect("a head and a body");
        (
            head.lines().next().unwrap_or_default().to_owned(),
            body.to_owned(),
        )
    }

    #[test]
    fn the_pull_request_answers_only_with_the_scenario_token() {
        let reported = Arc::new(Mutex::new(Vec::new()));
        let github = serve(0).expect("serve the scenario").reporting({
            let reported = reported.clone();
            move |request, status| {
                reported
                    .lock()
                    .unwrap()
                    .push((request.authorization.clone(), status));
            }
        });
        let path = format!("/repos/{OWNER}/{REPO}/pulls/{NUMBER}");

        let (status, body) = get(&github.url(), &path, Some(TOKEN));
        assert_eq!(status, "HTTP/1.1 200 OK");
        let pull: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        assert_eq!(pull["number"], NUMBER);
        assert_eq!(pull["title"], "Follow a renamed file in the reader");

        assert_eq!(get(&github.url(), &path, None).0, "HTTP/1.1 404 Not Found");
        assert_eq!(
            get(&github.url(), &path, Some("another")).0,
            "HTTP/1.1 404 Not Found"
        );
        assert_eq!(
            *reported.lock().unwrap(),
            [
                (Some(format!("Bearer {TOKEN}")), Some(200)),
                (None, Some(404)),
                (Some("Bearer another".to_owned()), Some(404)),
            ]
        );
    }

    #[test]
    fn the_thread_and_the_waiting_pull_requests_are_served() {
        let github = serve(0).expect("serve the scenario");
        let (status, body) = get(
            &github.url(),
            &format!("/repos/{OWNER}/{REPO}/pulls/{NUMBER}/comments"),
            Some(TOKEN),
        );
        assert_eq!(status, "HTTP/1.1 200 OK");
        let comments: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        assert_eq!(comments.as_array().map(Vec::len), Some(2));
        assert_eq!(comments[1]["in_reply_to_id"], 1001);

        let (status, body) = get(
            &github.url(),
            &format!(
                "/search/issues?q=is%3Apr%20review-requested%3A%40me%20repo%3A{OWNER}%2F{REPO}"
            ),
            Some(TOKEN),
        );
        assert_eq!(status, "HTTP/1.1 200 OK");
        let found: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        let numbers: Vec<_> = found["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["number"].as_u64())
            .collect();
        assert_eq!(numbers, WAITING.map(Some));
        for number in WAITING {
            let path = format!("/repos/{OWNER}/{REPO}/pulls/{number}");
            assert_eq!(get(&github.url(), &path, Some(TOKEN)).0, "HTTP/1.1 200 OK");
        }
    }
}
