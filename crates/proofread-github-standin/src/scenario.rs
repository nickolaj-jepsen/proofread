use std::collections::BTreeMap;

use crate::{
    Discussion, GitHub, GivenReaction, Hidden, PrFile, PullRequest, ReviewComment, Waiting,
};

pub const OWNER: &str = "octo";
pub const REPO: &str = "proofread";
pub const NUMBER: u64 = 12;
pub const WAITING: [u64; 2] = [13, 14];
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

pub fn discussion() -> Discussion {
    let at = |path, line| {
        move |id, in_reply_to, author, body, created_at| ReviewComment {
            id,
            in_reply_to,
            path,
            line: Some(line),
            original_line: line,
            side: "RIGHT",
            commit: HEAD_SHA,
            original_commit: HEAD_SHA,
            subject: "line",
            author,
            body,
            created_at,
        }
    };
    let (signature, fallback, notes) = (
        at("src/reader.rs", 2),
        at("src/reader.rs", 4),
        at("docs/reader.md", 3),
    );
    let gave = |comment, key, by: &str| GivenReaction {
        comment,
        key,
        by: by.to_owned(),
    };
    let mut old = fallback(
        1301,
        None,
        "linus",
        "Does this still compile on the **old** toolchain?",
        "2026-11-20T08:00:00Z",
    );
    (old.line, old.commit, old.original_commit) = (None, BASE_SHA, BASE_SHA);
    Discussion {
        review_comments: vec![
            fallback(
                1001,
                None,
                "hedy",
                "Should a missing previous path fall back to an **empty** text?",
                "2026-12-01T09:30:00Z",
            ),
            fallback(
                1002,
                Some(1001),
                "ada",
                "Yes: a file that is gone on both sides reads as empty.",
                "2026-12-01T10:05:00Z",
            ),
            fallback(
                1003,
                Some(1001),
                "linus",
                "Then `unwrap_or_default` hides a permission error as well. Do we want that?",
                "2026-12-02T08:12:00Z",
            ),
            fallback(
                1004,
                Some(1001),
                "ada",
                "Fair point. It was like that before, so I left it.",
                "2026-12-02T09:40:00Z",
            ),
            fallback(
                1005,
                Some(1001),
                "hedy",
                "Let us say so at least:\n\n```suggestion\n        .or_else(|_| \
                 std::fs::read_to_string(previous.unwrap_or(path)))\n        // Also when it may \
                 not be read.\n```\n\nThe rest can wait.",
                "2026-12-03T11:00:00Z",
            ),
            signature(
                1101,
                None,
                "linus",
                "Could `previous` be a `&Path`?",
                "2026-12-01T12:00:00Z",
            ),
            signature(
                1102,
                Some(1101),
                "ada",
                "Everything else here takes `&str`, so I kept it.",
                "2026-12-01T12:30:00Z",
            ),
            notes(
                1201,
                None,
                "hedy",
                "Say *which* history: Git's, or the review's?",
                "2026-12-02T15:00:00Z",
            ),
            old,
        ],
        conversation: Vec::new(),
        reviews: Vec::new(),
        resolved: BTreeMap::from([(1101, "linus".to_owned())]),
        reactions: vec![
            gave(1001, "THUMBS_UP", "ada"),
            gave(1001, "THUMBS_UP", "linus"),
            gave(1005, "HEART", "ada"),
            gave(1005, "EYES", "linus"),
        ],
        edited: vec![1005],
        starts: BTreeMap::from([(1001, 3)]),
    }
}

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
        assert_eq!(comments.as_array().map(Vec::len), Some(9));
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
