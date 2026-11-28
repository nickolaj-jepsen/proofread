//! A controlled local HTTP endpoint that stands in for the GitHub REST API.
//!
//! The real bundled GitHub plugin is pointed at this server through the host's
//! API-base override. The server answers the handful of read endpoints a pull
//! request needs, behaves like GitHub for a private repository (it answers
//! `404` to a request that carries no accepted credential), and records every
//! request it received so a test can assert what actually crossed the wire.
#![allow(dead_code)] // Each test target uses a different part of the endpoint.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// One changed file of a pull request, with the text on each side.
#[derive(Clone)]
pub struct PrFile {
    pub path: &'static str,
    pub previous: Option<&'static str>,
    pub status: &'static str,
    pub old: Option<&'static str>,
    pub new: Option<&'static str>,
}

/// One pull request the endpoint can serve.
#[derive(Clone)]
pub struct PullRequest {
    pub owner: &'static str,
    pub repo: &'static str,
    pub number: u64,
    pub title: &'static str,
    pub body: Option<&'static str>,
    pub base_ref: &'static str,
    pub base_sha: &'static str,
    pub head_ref: &'static str,
    pub head_sha: &'static str,
    pub merge_base_sha: &'static str,
    pub files: Vec<PrFile>,
}

/// One request the endpoint received.
#[derive(Clone, Debug)]
pub struct Received {
    pub method: String,
    /// The path and query exactly as sent.
    pub target: String,
    pub authorization: Option<String>,
    pub accept: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// A private repository answers `404`, as GitHub does without credentials.
    AsNotFound,
    /// The endpoint answers `401` without accepted credentials.
    AsUnauthorized,
}

struct Inner {
    pulls: BTreeMap<(String, String, u64), PullRequest>,
    /// The bearer token that unlocks the pulls, when they are private.
    required_token: Option<String>,
    hidden: Hidden,
    received: Vec<Received>,
    /// What a pull request used to be before it moved on: its old revisions
    /// still answer comparisons and file reads, as a real forge's do.
    superseded: Vec<PullRequest>,
}

/// The running endpoint. Dropping it stops the server.
pub struct GitHub {
    address: SocketAddr,
    inner: Arc<Mutex<Inner>>,
    stop: Arc<AtomicBool>,
}

impl GitHub {
    pub fn serving(pulls: impl IntoIterator<Item = PullRequest>) -> Self {
        Self::serving_at("127.0.0.1:0", pulls)
    }

    /// Serve on a specific address, such as one a test saw refuse connections.
    pub fn serving_at(address: &str, pulls: impl IntoIterator<Item = PullRequest>) -> Self {
        let pulls = pulls
            .into_iter()
            .map(|pr| ((pr.owner.to_owned(), pr.repo.to_owned(), pr.number), pr))
            .collect();
        let inner = Arc::new(Mutex::new(Inner {
            pulls,
            required_token: None,
            hidden: Hidden::AsNotFound,
            received: Vec::new(),
            superseded: Vec::new(),
        }));
        let listener = TcpListener::bind(address).expect("bind the local endpoint");
        let address = listener.local_addr().expect("endpoint address");
        listener
            .set_nonblocking(true)
            .expect("non-blocking endpoint");
        let stop = Arc::new(AtomicBool::new(false));
        {
            let inner = inner.clone();
            let stop = stop.clone();
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let inner = inner.clone();
                            thread::spawn(move || serve(stream, &inner));
                        }
                        Err(_) => thread::sleep(Duration::from_millis(2)),
                    }
                }
            });
        }
        Self {
            address,
            inner,
            stop,
        }
    }

    /// Make the pull requests private: only this bearer token unlocks them.
    pub fn require_token(self, token: &str, hidden: Hidden) -> Self {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.required_token = Some(token.to_owned());
            inner.hidden = hidden;
        }
        self
    }

    /// Move a pull request on to new revisions: it is now `pull`, and what it
    /// was before still answers requests that name its old revisions.
    pub fn advance(&self, pull: PullRequest) {
        let mut inner = self.inner.lock().unwrap();
        let key = (pull.owner.to_owned(), pull.repo.to_owned(), pull.number);
        if let Some(old) = inner.pulls.insert(key, pull) {
            inner.superseded.push(old);
        }
    }

    /// The base URL the plugin's API requests are sent to.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Every request received so far, in order.
    pub fn received(&self) -> Vec<Received> {
        self.inner.lock().unwrap().received.clone()
    }

    /// The `Authorization` values of the requests received, in order.
    pub fn authorizations(&self) -> Vec<Option<String>> {
        self.received()
            .into_iter()
            .map(|request| request.authorization)
            .collect()
    }

    /// Forget what was received, between two phases of one test.
    pub fn clear_received(&self) {
        self.inner.lock().unwrap().received.clear();
    }
}

impl Drop for GitHub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A local address nothing listens on, for connection-failure tests.
pub fn refused_address() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a throwaway port");
    let address = listener.local_addr().expect("throwaway address");
    drop(listener);
    address
}

fn serve(mut stream: TcpStream, inner: &Mutex<Inner>) {
    stream.set_nonblocking(false).ok();
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    let text = String::from_utf8_lossy(&buffer).into_owned();
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let received = Received {
        method,
        target: target.clone(),
        authorization: headers.get("authorization").cloned(),
        accept: headers.get("accept").cloned(),
        user_agent: headers.get("user-agent").cloned(),
    };
    let (status, content_type, body) = {
        let mut inner = inner.lock().unwrap();
        let response = route(&inner, &received);
        inner.received.push(received);
        response
    };
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn json(value: serde_json::Value) -> (u16, &'static str, Vec<u8>) {
    (
        200,
        "application/json",
        serde_json::to_vec(&value).expect("serialize"),
    )
}

fn hidden(inner: &Inner) -> (u16, &'static str, Vec<u8>) {
    match inner.hidden {
        Hidden::AsNotFound => (
            404,
            "application/json",
            br#"{"message":"Not Found"}"#.to_vec(),
        ),
        Hidden::AsUnauthorized => (
            401,
            "application/json",
            br#"{"message":"Bad credentials"}"#.to_vec(),
        ),
    }
}

fn route(inner: &Inner, request: &Received) -> (u16, &'static str, Vec<u8>) {
    let path = request.target.split('?').next().unwrap_or_default();
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let ["repos", owner, repo, kind, rest @ ..] = segments.as_slice() else {
        return (
            404,
            "application/json",
            br#"{"message":"Not Found"}"#.to_vec(),
        );
    };
    let unlocked = match &inner.required_token {
        None => true,
        Some(token) => request.authorization.as_deref() == Some(format!("Bearer {token}").as_str()),
    };
    let pulls: Vec<&PullRequest> = inner
        .pulls
        .values()
        .filter(|pr| pr.owner == *owner && pr.repo == *repo)
        .collect();
    if !unlocked {
        return hidden(inner);
    }
    if pulls.is_empty() {
        return (
            404,
            "application/json",
            br#"{"message":"Not Found"}"#.to_vec(),
        );
    }
    // Comparisons and file reads answer the revisions a pull request has now and
    // the ones it had before it moved.
    let revisions: Vec<&PullRequest> = pulls
        .iter()
        .copied()
        .chain(
            inner
                .superseded
                .iter()
                .filter(|pr| pr.owner == *owner && pr.repo == *repo),
        )
        .collect();
    match (*kind, rest) {
        ("pulls", [number]) => {
            let Some(pr) = number
                .parse::<u64>()
                .ok()
                .and_then(|number| pulls.iter().find(|pr| pr.number == number))
            else {
                return (
                    404,
                    "application/json",
                    br#"{"message":"Not Found"}"#.to_vec(),
                );
            };
            json(serde_json::json!({
                "number": pr.number,
                "title": pr.title,
                "body": pr.body,
                "state": "open",
                "changed_files": pr.files.len(),
                "user": {"login": "ada"},
                "base": {"ref": pr.base_ref, "sha": pr.base_sha},
                "head": {"ref": pr.head_ref, "sha": pr.head_sha},
            }))
        }
        ("compare", [range]) => {
            let Some(pr) = revisions
                .iter()
                .find(|pr| *range == format!("{}...{}", pr.base_sha, pr.head_sha))
            else {
                return (
                    404,
                    "application/json",
                    br#"{"message":"Not Found"}"#.to_vec(),
                );
            };
            let files: Vec<_> = pr
                .files
                .iter()
                .map(|file| {
                    let mut value = serde_json::json!({
                        "filename": file.path,
                        "status": file.status,
                    });
                    if let Some(previous) = file.previous {
                        value["previous_filename"] = previous.into();
                    }
                    value
                })
                .collect();
            json(serde_json::json!({
                "merge_base_commit": {"sha": pr.merge_base_sha},
                "files": files,
            }))
        }
        ("contents", path) => {
            let path = path.join("/");
            let reference = request
                .target
                .split_once("?ref=")
                .map(|(_, reference)| reference.split('&').next().unwrap_or_default())
                .unwrap_or_default();
            for pr in revisions {
                for file in &pr.files {
                    if reference == pr.head_sha
                        && file.path == path
                        && let Some(text) = file.new
                    {
                        return (200, "text/plain", text.as_bytes().to_vec());
                    }
                    if reference == pr.merge_base_sha
                        && file.previous.unwrap_or(file.path) == path
                        && let Some(text) = file.old
                    {
                        return (200, "text/plain", text.as_bytes().to_vec());
                    }
                }
            }
            (
                404,
                "application/json",
                br#"{"message":"Not Found"}"#.to_vec(),
            )
        }
        _ => (
            404,
            "application/json",
            br#"{"message":"Not Found"}"#.to_vec(),
        ),
    }
}
