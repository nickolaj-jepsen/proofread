pub mod scenario;

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone)]
pub struct PrFile {
    pub path: &'static str,
    pub previous: Option<&'static str>,
    pub status: &'static str,
    pub old: Option<&'static str>,
    pub new: Option<&'static str>,
}

pub fn many_files(count: usize, directories: usize) -> Vec<PrFile> {
    let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    (0..count)
        .map(|index| PrFile {
            path: leak(format!("src/d{:02}/file{index:03}.rs", index % directories)),
            previous: None,
            status: "modified",
            old: Some(leak(format!("fn old_{index}() {{}}\n"))),
            new: Some(leak(format!(
                "fn old_{index}() {{}}\nfn new_{index}() {{}}\n"
            ))),
        })
        .collect()
}

pub fn commit_sha(number: usize) -> String {
    format!("c{number:06x}{:033x}", 0)
}

pub fn many_commits(count: usize) -> Vec<PrCommit> {
    (0..count)
        .map(|index| PrCommit {
            sha: commit_sha(index + 1),
            parents: vec![if index == 0 {
                format!("{:040x}", 0xba5e_u64)
            } else {
                commit_sha(index)
            }],
            message: format!("Step {index}\n\nWhat step {index} does."),
            author: "Ada".to_owned(),
            date: "2026-03-04T10:00:00Z".to_owned(),
        })
        .collect()
}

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

#[derive(Clone)]
pub struct Waiting {
    pub number: u64,
    pub title: &'static str,
    pub author: &'static str,
}

#[derive(Clone)]
pub struct PrCommit {
    pub sha: String,
    pub parents: Vec<String>,
    pub message: String,
    pub author: String,
    pub date: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trees {
    Serve,
    Truncated,
    Status(u16),
    /// Refuse the `{sha}:{directory}` form, which GitHub's documentation does
    /// not describe (it says only "the SHA1 value or ref name"), with this
    /// status, and serve every other request.
    RefuseDirectoryForm(u16),
}

#[derive(Clone)]
pub struct ReviewComment {
    pub id: u64,
    pub in_reply_to: Option<u64>,
    pub path: &'static str,
    pub line: Option<u64>,
    pub original_line: u64,
    pub side: &'static str,
    pub commit: &'static str,
    pub original_commit: &'static str,
    pub subject: &'static str,
    pub author: &'static str,
    pub body: &'static str,
    pub created_at: &'static str,
}

#[derive(Clone)]
pub struct ConversationComment {
    pub id: u64,
    pub author: &'static str,
    pub body: &'static str,
    pub created_at: &'static str,
}

#[derive(Clone)]
pub struct ReviewSummary {
    pub id: u64,
    pub author: &'static str,
    pub state: &'static str,
    pub body: &'static str,
    pub submitted_at: &'static str,
}

#[derive(Clone, Default)]
pub struct Discussion {
    pub review_comments: Vec<ReviewComment>,
    pub conversation: Vec<ConversationComment>,
    pub reviews: Vec<ReviewSummary>,
    /// Who resolved a thread, by its first comment.
    pub resolved: BTreeMap<u64, String>,
    pub reactions: Vec<GivenReaction>,
    pub edited: Vec<u64>,
    /// The first line of a comment about several lines.
    pub starts: BTreeMap<u64, u64>,
}

#[derive(Clone)]
pub struct GivenReaction {
    pub comment: u64,
    /// GitHub's GraphQL name of it, such as `THUMBS_UP`.
    pub key: &'static str,
    pub by: String,
}

/// GitHub's GraphQL names of its reactions, and what REST calls them.
const REACTIONS: [(&str, &str); 8] = [
    ("THUMBS_UP", "+1"),
    ("THUMBS_DOWN", "-1"),
    ("LAUGH", "laugh"),
    ("HOORAY", "hooray"),
    ("CONFUSED", "confused"),
    ("HEART", "heart"),
    ("ROCKET", "rocket"),
    ("EYES", "eyes"),
];

/// What a change over GraphQL is answered with.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActBehavior {
    Accept,
    /// As GitHub refuses a token: status 200, and `errors` in the body.
    Forbid,
    Drop,
    /// Makes the change and hangs up.
    AcceptThenDrop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReplyBehavior {
    Accept,
    Reject(u16),
    Drop,
    Hold,
    AcceptThenDrop,
}

#[derive(Clone, Debug)]
pub struct Received {
    pub method: String,
    pub target: String,
    pub authorization: Option<String>,
    pub accept: Option<String>,
    pub user_agent: Option<String>,
    pub content_type: Option<String>,
    pub body: Option<String>,
}

impl Received {
    pub fn writes(&self) -> bool {
        self.method != "GET"
            && !self
                .document()
                .is_some_and(|text| text.starts_with("query"))
    }

    /// The GraphQL document this request carries.
    pub fn document(&self) -> Option<String> {
        self.graphql()?["query"].as_str().map(str::to_owned)
    }

    pub fn graphql(&self) -> Option<serde_json::Value> {
        (self.target == "/graphql")
            .then(|| serde_json::from_str(self.body.as_deref()?).ok())
            .flatten()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// A private repository answers `404`, as GitHub does without credentials.
    AsNotFound,
    AsUnauthorized,
}

struct Inner {
    pulls: BTreeMap<(String, String, u64), PullRequest>,
    required_token: Option<String>,
    hidden: Hidden,
    contents_refused: bool,
    files_refused: bool,
    received: Vec<Received>,
    superseded: Vec<PullRequest>,
    discussions: BTreeMap<(String, String, u64), Discussion>,
    page_size: usize,
    reply: ReplyBehavior,
    review: ReplyBehavior,
    review_hold: Option<Arc<ReviewHold>>,
    review_message: Option<String>,
    /// The diff each file has in a comparison, by path. A file with no entry
    /// has no `patch`, as a large or binary file has none on GitHub.
    patches: BTreeMap<String, String>,
    login: &'static str,
    created: Vec<serde_json::Value>,
    created_reviews: u64,
    discussion_failure: Option<u16>,
    delays: BTreeMap<u64, Duration>,
    modes: BTreeMap<String, (Option<String>, Option<String>)>,
    trees: Trees,
    compare_cap: usize,
    commits: BTreeMap<(String, String, String), Vec<PrCommit>>,
    head_repositories: BTreeMap<(String, String, u64), String>,
    compare_failure: Option<u16>,
    waiting: BTreeMap<(String, String), Vec<Waiting>>,
    waiting_failure: Option<u16>,
    waiting_is_incomplete: bool,
    waiting_delays: BTreeMap<(String, String), Duration>,
    report: Option<Report>,
    content_delay: Duration,
    sign_in: Option<SignIn>,
    /// The tokens `/user` knows beside the required one, and whose they are.
    accounts: BTreeMap<String, String>,
    account_failure: Option<(u16, String)>,
    account_delays: BTreeMap<String, Duration>,
    act: ActBehavior,
    graphql_failure: Option<u16>,
}

struct SignIn {
    token: String,
    state: SignInState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SignInState {
    Pending,
    Approved,
    Denied,
    /// The code was not approved in time.
    Expired,
}

pub const SIGN_IN_CODE: &str = "PROO-FRED";

/// What [`GitHub::reporting`] is told: each request, and the status it was
/// answered with (`None` when the endpoint hung up without answering).
type Report = Box<dyn Fn(&Received, Option<u16>) + Send>;

pub struct GitHub {
    address: SocketAddr,
    inner: Arc<Mutex<Inner>>,
    stop: Arc<AtomicBool>,
}

impl GitHub {
    pub fn serving(pulls: impl IntoIterator<Item = PullRequest>) -> Self {
        Self::serving_at("127.0.0.1:0", pulls)
    }

    pub fn serving_at(address: &str, pulls: impl IntoIterator<Item = PullRequest>) -> Self {
        Self::try_serving_at(address, pulls).expect("bind the local endpoint")
    }

    pub fn try_serving_at(
        address: &str,
        pulls: impl IntoIterator<Item = PullRequest>,
    ) -> std::io::Result<Self> {
        let pulls = pulls
            .into_iter()
            .map(|pr| ((pr.owner.to_owned(), pr.repo.to_owned(), pr.number), pr))
            .collect();
        let inner = Arc::new(Mutex::new(Inner {
            pulls,
            required_token: None,
            hidden: Hidden::AsNotFound,
            contents_refused: false,
            files_refused: false,
            received: Vec::new(),
            superseded: Vec::new(),
            discussions: BTreeMap::new(),
            page_size: 100,
            reply: ReplyBehavior::Accept,
            review: ReplyBehavior::Accept,
            review_hold: None,
            review_message: None,
            patches: BTreeMap::new(),
            login: "grace",
            created: Vec::new(),
            created_reviews: 0,
            discussion_failure: None,
            delays: BTreeMap::new(),
            modes: BTreeMap::new(),
            trees: Trees::Serve,
            compare_cap: 300,
            commits: BTreeMap::new(),
            head_repositories: BTreeMap::new(),
            compare_failure: None,
            waiting: BTreeMap::new(),
            waiting_failure: None,
            waiting_is_incomplete: false,
            waiting_delays: BTreeMap::new(),
            report: None,
            content_delay: Duration::ZERO,
            sign_in: None,
            accounts: BTreeMap::new(),
            account_failure: None,
            account_delays: BTreeMap::new(),
            act: ActBehavior::Accept,
            graphql_failure: None,
        }));
        let listener = TcpListener::bind(address)?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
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
        Ok(Self {
            address,
            inner,
            stop,
        })
    }

    pub fn require_token(self, token: &str, hidden: Hidden) -> Self {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.required_token = Some(token.to_owned());
            inner.hidden = hidden;
        }
        self
    }

    /// Whether the token lacks "Contents: read-only": a pull request is then
    /// described, but its comparison, trees and files are refused.
    pub fn refuse_contents(&self, refused: bool) {
        self.inner.lock().unwrap().contents_refused = refused;
    }

    /// Whether the files are refused of a pull request that opens all the same.
    pub fn refuse_files(&self, refused: bool) {
        self.inner.lock().unwrap().files_refused = refused;
    }

    /// Another token that `/user` answers, with whose it is. Without one, and
    /// with no token required, `/user` takes any.
    pub fn with_account(self, token: &str, login: &str) -> Self {
        self.inner
            .lock()
            .unwrap()
            .accounts
            .insert(token.to_owned(), login.to_owned());
        self
    }

    /// What `/user` answers instead of an account, with GitHub's `message`.
    pub fn fail_account(&self, failure: Option<(u16, &str)>) {
        self.inner.lock().unwrap().account_failure =
            failure.map(|(status, message)| (status, message.to_owned()));
    }

    pub fn delay_account(&self, token: &str, delay: Duration) {
        self.inner
            .lock()
            .unwrap()
            .account_delays
            .insert(token.to_owned(), delay);
    }

    /// From now on only `token` opens a repository.
    pub fn change_token(&self, token: &str) {
        self.inner.lock().unwrap().required_token = Some(token.to_owned());
    }

    /// Serve the device flow, asking to be polled every second; it gives
    /// `token` once [`set_sign_in`](Self::set_sign_in) approves it.
    pub fn signing_in(self, token: &str) -> Self {
        self.inner.lock().unwrap().sign_in = Some(SignIn {
            token: token.to_owned(),
            state: SignInState::Pending,
        });
        self
    }

    pub fn set_sign_in(&self, state: SignInState) {
        if let Some(sign_in) = &mut self.inner.lock().unwrap().sign_in {
            sign_in.state = state;
        }
    }

    pub fn reporting(self, report: impl Fn(&Received, Option<u16>) + Send + 'static) -> Self {
        self.inner.lock().unwrap().report = Some(Box::new(report));
        self
    }

    pub fn with_discussion(
        self,
        owner: &str,
        repo: &str,
        number: u64,
        discussion: Discussion,
    ) -> Self {
        self.inner
            .lock()
            .unwrap()
            .discussions
            .insert((owner.to_owned(), repo.to_owned(), number), discussion);
        self
    }

    pub fn set_discussion(&self, owner: &str, repo: &str, number: u64, discussion: Discussion) {
        self.inner
            .lock()
            .unwrap()
            .discussions
            .insert((owner.to_owned(), repo.to_owned(), number), discussion);
    }

    pub fn paginating(self, size: usize) -> Self {
        self.inner.lock().unwrap().page_size = size;
        self
    }

    pub fn with_waiting(self, owner: &str, repo: &str, waiting: Vec<Waiting>) -> Self {
        self.set_waiting(owner, repo, waiting);
        self
    }

    pub fn set_waiting(&self, owner: &str, repo: &str, waiting: Vec<Waiting>) {
        self.inner
            .lock()
            .unwrap()
            .waiting
            .insert((owner.to_owned(), repo.to_owned()), waiting);
    }

    pub fn fail_waiting(&self, status: Option<u16>) {
        self.inner.lock().unwrap().waiting_failure = status;
    }

    /// As the search answers when it runs out of time.
    pub fn leave_waiting_incomplete(&self, is_incomplete: bool) {
        self.inner.lock().unwrap().waiting_is_incomplete = is_incomplete;
    }

    pub fn delay_waiting(&self, owner: &str, repo: &str, delay: Duration) {
        self.inner
            .lock()
            .unwrap()
            .waiting_delays
            .insert((owner.to_owned(), repo.to_owned()), delay);
    }

    /// The test executor runs a read inline when the window next waits, so a
    /// test sees a file as being read only until its next wait: in the same
    /// closure that started the read.
    pub fn delay_contents(&self, delay: Duration) {
        self.inner.lock().unwrap().content_delay = delay;
    }

    pub fn fail_discussions(&self, status: Option<u16>) {
        self.inner.lock().unwrap().discussion_failure = status;
    }

    pub fn delay_discussion(&self, number: u64, delay: Duration) {
        self.inner.lock().unwrap().delays.insert(number, delay);
    }

    pub fn on_reply(&self, behavior: ReplyBehavior) {
        self.inner.lock().unwrap().reply = behavior;
    }

    pub fn on_act(&self, behavior: ActBehavior) {
        self.inner.lock().unwrap().act = behavior;
    }

    pub fn fail_graphql(&self, status: Option<u16>) {
        self.inner.lock().unwrap().graphql_failure = status;
    }

    pub fn on_review(&self, behavior: ReplyBehavior) {
        self.inner.lock().unwrap().review = behavior;
    }

    pub fn hold_next_review(&self) -> Arc<ReviewHold> {
        let hold = Arc::new(ReviewHold::default());
        let mut inner = self.inner.lock().unwrap();
        inner.review_hold = Some(hold.clone());
        hold
    }

    pub fn reject_reviews_with(&self, status: u16, message: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.review = ReplyBehavior::Reject(status);
        inner.review_message = Some(message.to_owned());
    }

    pub fn with_patch(self, path: &str, patch: &str) -> Self {
        self.inner
            .lock()
            .unwrap()
            .patches
            .insert(path.to_owned(), patch.to_owned());
        self
    }

    pub fn set_patch(&self, path: &str, patch: Option<&str>) {
        let mut inner = self.inner.lock().unwrap();
        match patch {
            Some(patch) => inner.patches.insert(path.to_owned(), patch.to_owned()),
            None => inner.patches.remove(path),
        };
    }

    pub fn with_modes(self, path: &str, original: &str, modified: &str) -> Self {
        self.inner.lock().unwrap().modes.insert(
            path.to_owned(),
            (Some(original.to_owned()), Some(modified.to_owned())),
        );
        self
    }

    pub fn set_modes(&self, path: &str, original: &str, modified: &str) {
        self.inner.lock().unwrap().modes.insert(
            path.to_owned(),
            (Some(original.to_owned()), Some(modified.to_owned())),
        );
    }

    pub fn on_trees(&self, behavior: Trees) {
        self.inner.lock().unwrap().trees = behavior;
    }

    pub fn capping_compare_at(self, files: usize) -> Self {
        self.inner.lock().unwrap().compare_cap = files;
        self
    }

    pub fn fail_comparisons(&self, status: Option<u16>) {
        self.inner.lock().unwrap().compare_failure = status;
    }

    pub fn with_commits(self, owner: &str, repo: &str, head: &str, commits: Vec<PrCommit>) -> Self {
        self.inner.lock().unwrap().commits.insert(
            (owner.to_owned(), repo.to_owned(), head.to_owned()),
            commits,
        );
        self
    }

    pub fn with_head_repository(
        self,
        owner: &str,
        repo: &str,
        number: u64,
        head_repository: &str,
    ) -> Self {
        self.inner.lock().unwrap().head_repositories.insert(
            (owner.to_owned(), repo.to_owned(), number),
            head_repository.to_owned(),
        );
        self
    }

    pub fn review_posts(&self) -> Vec<Received> {
        self.writes()
            .into_iter()
            .filter(|request| request.target.ends_with("/reviews"))
            .collect()
    }

    pub fn login(&self) -> &'static str {
        self.inner.lock().unwrap().login
    }

    pub fn writes(&self) -> Vec<Received> {
        self.received()
            .into_iter()
            .filter(Received::writes)
            .collect()
    }

    pub fn advance(&self, pull: PullRequest) {
        let mut inner = self.inner.lock().unwrap();
        let key = (pull.owner.to_owned(), pull.repo.to_owned(), pull.number);
        if let Some(old) = inner.pulls.insert(key, pull) {
            inner.superseded.push(old);
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(100));
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn received(&self) -> Vec<Received> {
        self.inner.lock().unwrap().received.clone()
    }

    pub fn authorizations(&self) -> Vec<Option<String>> {
        self.received()
            .into_iter()
            .map(|request| request.authorization)
            .collect()
    }

    pub fn clear_received(&self) {
        self.inner.lock().unwrap().received.clear();
    }
}

impl Drop for GitHub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn refused_address() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a throwaway port");
    let address = listener.local_addr().expect("throwaway address");
    drop(listener);
    address
}

#[derive(Default)]
pub struct ReviewHold {
    released: Mutex<bool>,
    changed: Condvar,
}

const HOLD: Duration = Duration::from_secs(120);

impl ReviewHold {
    pub fn release(&self) {
        *self
            .released
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        self.changed.notify_all();
    }

    fn wait(&self) {
        let deadline = std::time::Instant::now() + HOLD;
        let mut released = self
            .released
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*released {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return;
            }
            let (waiting, _) = self
                .changed
                .wait_timeout(released, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            released = waiting;
        }
    }
}

impl Drop for ReviewHold {
    fn drop(&mut self) {
        self.release();
    }
}

struct Answer {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    link: Option<String>,
    hang_up: bool,
    delay: Duration,
    hold: Option<Arc<ReviewHold>>,
}

impl From<(u16, &'static str, Vec<u8>)> for Answer {
    fn from((status, content_type, body): (u16, &'static str, Vec<u8>)) -> Self {
        Self {
            status,
            content_type,
            body,
            link: None,
            hang_up: false,
            delay: Duration::ZERO,
            hold: None,
        }
    }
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
    let split = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("the head ended")
        + 4;
    let text = String::from_utf8_lossy(&buffer[..split]).into_owned();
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
    let length: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = buffer[split..].to_vec();
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => body.extend_from_slice(&chunk[..read]),
        }
    }
    let received = Received {
        method,
        target: target.clone(),
        authorization: headers.get("authorization").cloned(),
        accept: headers.get("accept").cloned(),
        user_agent: headers.get("user-agent").cloned(),
        content_type: headers.get("content-type").cloned(),
        body: (length > 0).then(|| String::from_utf8_lossy(&body).into_owned()),
    };
    let host = headers.get("host").cloned().unwrap_or_default();
    let answer = {
        let mut inner = inner.lock().unwrap();
        let answer = route(&mut inner, &received, &host);
        if let Some(report) = &inner.report {
            report(&received, (!answer.hang_up).then_some(answer.status));
        }
        inner.received.push(received);
        answer
    };
    if !answer.delay.is_zero() {
        thread::sleep(answer.delay);
    }
    if let Some(hold) = &answer.hold {
        hold.wait();
    }
    if answer.hang_up {
        return;
    }
    let reason = match answer.status {
        200 => "OK",
        201 => "Created",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let link = answer
        .link
        .map(|link| format!("Link: {link}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\n{link}Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        answer.status,
        answer.content_type,
        answer.body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&answer.body);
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

fn read_route(inner: &Inner, request: &Received) -> (u16, &'static str, Vec<u8>) {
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
    if (inner.contents_refused && matches!(*kind, "compare" | "contents" | "git"))
        || (inner.files_refused && *kind == "contents")
    {
        return (
            403,
            "application/json",
            br#"{"message":"Resource not accessible by personal access token"}"#.to_vec(),
        );
    }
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
        // The open pull requests of one head, `head={owner}:{branch}`, as
        // GitHub filters them: by the head repository's owner and the branch.
        ("pulls", []) => {
            let query = request
                .target
                .split_once('?')
                .map_or("", |(_, query)| query);
            let value = |name: &str| {
                query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
                    .map(percent_decode)
            };
            let head = value("head").unwrap_or_default();
            let items: Vec<serde_json::Value> = pulls
                .iter()
                .filter(|pr| head.is_empty() || head == format!("{}:{}", pr.owner, pr.head_ref))
                .map(|pr| {
                    serde_json::json!({
                        "number": pr.number,
                        "title": pr.title,
                        "state": "open",
                        "user": {"login": inner.login},
                        "html_url": format!(
                            "https://github.com/{}/{}/pull/{}",
                            pr.owner, pr.repo, pr.number
                        ),
                        "head": {
                            "ref": pr.head_ref,
                            "sha": pr.head_sha,
                            "repo": {"full_name": inner
                                .head_repositories
                                .get(&(pr.owner.to_owned(), pr.repo.to_owned(), pr.number))
                                .cloned()
                                .unwrap_or_else(|| format!("{}/{}", pr.owner, pr.repo))},
                        },
                    })
                })
                .collect();
            (
                200,
                "application/json",
                serde_json::to_vec(&items).expect("serializes"),
            )
        }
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
        ("pulls", [number, "commits"]) => {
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
            let commits: Vec<_> = inner
                .commits
                .get(&(
                    (*owner).to_owned(),
                    (*repo).to_owned(),
                    pr.head_sha.to_owned(),
                ))
                .map(|commits| commits.iter().map(commit_json).collect())
                .unwrap_or_default();
            json(serde_json::Value::Array(commits))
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
                    if let Some(patch) = inner.patches.get(file.path) {
                        value["patch"] = patch.as_str().into();
                    }
                    if let Some(text) = file.new.or(file.old) {
                        value["sha"] = blob_sha(text).into();
                    }
                    value
                })
                .collect();
            let commits: Vec<_> = inner
                .commits
                .get(&(
                    (*owner).to_owned(),
                    (*repo).to_owned(),
                    pr.head_sha.to_owned(),
                ))
                .map(|commits| commits.iter().map(commit_json).collect())
                .unwrap_or_default();
            json(serde_json::json!({
                "merge_base_commit": {"sha": pr.merge_base_sha},
                "total_commits": commits.len(),
                "commits": commits,
                "files": files,
            }))
        }
        ("git", ["trees", spec @ ..]) => {
            let spec = spec.join("/");
            tree(inner, &revisions, &spec, request)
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

fn blob_sha(text: &str) -> String {
    use std::hash::{Hash as _, Hasher as _};
    let mut first = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut first);
    let mut second = std::collections::hash_map::DefaultHasher::new();
    (text, 7u8).hash(&mut second);
    format!(
        "{:016x}{:016x}{:08x}",
        first.finish(),
        second.finish(),
        text.len()
    )
}

fn commit_json(commit: &PrCommit) -> serde_json::Value {
    serde_json::json!({
        "sha": commit.sha,
        "parents": commit.parents.iter().map(|parent| serde_json::json!({"sha": parent})).collect::<Vec<_>>(),
        "commit": {
            "message": commit.message,
            "author": {"name": commit.author, "date": commit.date},
        },
        "html_url": format!("https://github.com/octo/proofread/commit/{}", commit.sha),
    })
}

fn tree(
    inner: &Inner,
    revisions: &[&PullRequest],
    spec: &str,
    request: &Received,
) -> (u16, &'static str, Vec<u8>) {
    if let Trees::Status(status) = inner.trees {
        return (
            status,
            "application/json",
            br#"{"message":"Not Found"}"#.to_vec(),
        );
    }
    if let Trees::RefuseDirectoryForm(status) = inner.trees
        && spec.contains(':')
    {
        return (
            status,
            "application/json",
            br#"{"message":"Not Found"}"#.to_vec(),
        );
    }
    let (sha, directory) = spec.split_once(':').unwrap_or((spec, ""));
    let mut entries: Vec<(String, String, String)> = Vec::new();
    for pr in revisions {
        for file in &pr.files {
            let mode = |side: usize| {
                inner
                    .modes
                    .get(file.path)
                    .and_then(|modes| {
                        if side == 0 {
                            modes.0.clone()
                        } else {
                            modes.1.clone()
                        }
                    })
                    .unwrap_or_else(|| "100644".to_owned())
            };
            if pr.merge_base_sha == sha
                && let Some(text) = file.old
            {
                entries.push((
                    file.previous.unwrap_or(file.path).to_owned(),
                    mode(0),
                    blob_sha(text),
                ));
            }
            if pr.head_sha == sha
                && let Some(text) = file.new
            {
                entries.push((file.path.to_owned(), mode(1), blob_sha(text)));
            }
        }
    }
    entries.dedup();
    if !revisions
        .iter()
        .any(|pr| pr.merge_base_sha == sha || pr.head_sha == sha)
    {
        return (
            404,
            "application/json",
            br#"{"message":"Not Found"}"#.to_vec(),
        );
    }
    let recursive = request.target.contains("recursive=1");
    let mut listed = Vec::new();
    if recursive {
        for (path, mode, id) in &entries {
            listed.push(serde_json::json!({"path": path, "mode": mode, "type": "blob", "sha": id}));
        }
        let truncated = inner.trees == Trees::Truncated;
        if truncated {
            listed.truncate(listed.len() / 2);
        }
        return json(serde_json::json!({"sha": sha, "tree": listed, "truncated": truncated}));
    }
    let prefix = if directory.is_empty() {
        String::new()
    } else {
        format!("{directory}/")
    };
    let mut seen_directories = std::collections::BTreeSet::new();
    let mut any = directory.is_empty();
    for (path, mode, id) in &entries {
        let Some(rest) = path.strip_prefix(&prefix) else {
            continue;
        };
        any = true;
        match rest.split_once('/') {
            Some((name, _)) => {
                if seen_directories.insert(name.to_owned()) {
                    listed.push(serde_json::json!({
                        "path": name, "mode": "040000", "type": "tree", "sha": blob_sha(name)
                    }));
                }
            }
            None => {
                listed.push(
                    serde_json::json!({"path": rest, "mode": mode, "type": "blob", "sha": id}),
                );
            }
        }
    }
    if !any {
        return (
            404,
            "application/json",
            br#"{"message":"Not Found"}"#.to_vec(),
        );
    }
    let truncated = inner.trees == Trees::Truncated;
    if truncated {
        listed.truncate(listed.len() / 2);
    }
    json(serde_json::json!({"sha": sha, "tree": listed, "truncated": truncated}))
}

/// Pages a comparison as GitHub documents it: `per_page` and `page` page the
/// commits; the changed files are only on the first page and are at most
/// `compare_cap` (300) for the whole comparison, with no flag saying more
/// existed; without either parameter the commits are limited to 250 and the
/// last of them is the most recent of the entire comparison.
fn page_comparison(inner: &Inner, request: &Received, host: &str, answer: &mut Answer) {
    if answer.status != 200 {
        return;
    }
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&answer.body) else {
        return;
    };
    let per_page = query_number(&request.target, "per_page");
    let page_number = query_number(&request.target, "page");
    let page = page_number.unwrap_or(1).max(1);
    let files: Vec<_> = value["files"].as_array().cloned().unwrap_or_default();
    value["files"] = serde_json::Value::Array(if page == 1 {
        files.into_iter().take(inner.compare_cap).collect()
    } else {
        Vec::new()
    });
    let commits: Vec<_> = value["commits"].as_array().cloned().unwrap_or_default();
    if per_page.is_none() && page_number.is_none() {
        value["commits"] = serde_json::Value::Array(if commits.len() > 250 {
            commits[..249]
                .iter()
                .chain(commits.last())
                .cloned()
                .collect()
        } else {
            commits
        });
        answer.body = serde_json::to_vec(&value).expect("serialize");
        return;
    }
    let per_page = per_page.unwrap_or(30).clamp(1, 100);
    let start = (page - 1) * per_page;
    let more = start + per_page < commits.len();
    value["commits"] = commits.into_iter().skip(start).take(per_page).collect();
    answer.body = serde_json::to_vec(&value).expect("serialize");
    if more {
        let path = request.target.split('?').next().unwrap_or_default();
        answer.link = Some(format!(
            "<http://{host}{path}?per_page={per_page}&page={}>; rel=\"next\"",
            page + 1
        ));
    }
}

fn not_found() -> Answer {
    (
        404,
        "application/json",
        br#"{"message":"Not Found"}"#.to_vec(),
    )
        .into()
}

fn json_answer(status: u16, value: serde_json::Value) -> Answer {
    (
        status,
        "application/json",
        serde_json::to_vec(&value).expect("serialize"),
    )
        .into()
}

fn query_number(target: &str, name: &str) -> Option<usize> {
    target
        .split_once('?')?
        .1
        .split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
        .and_then(|value| value.parse().ok())
}

fn page(inner: &Inner, request: &Received, host: &str, items: Vec<serde_json::Value>) -> Answer {
    let path = request.target.split('?').next().unwrap_or_default();
    let per_page = query_number(&request.target, "per_page")
        .unwrap_or(30)
        .min(inner.page_size)
        .max(1);
    let page = query_number(&request.target, "page").unwrap_or(1).max(1);
    let start = (page - 1) * per_page;
    let slice: Vec<_> = items.iter().skip(start).take(per_page).cloned().collect();
    let mut answer = json_answer(200, serde_json::Value::Array(slice));
    if start + per_page < items.len() {
        answer.link = Some(format!(
            "<http://{host}{path}?per_page={per_page}&page={}>; rel=\"next\"",
            page + 1
        ));
    }
    answer
}

fn reaction_counts(discussion: &Discussion, comment: u64) -> serde_json::Value {
    let mut counts = serde_json::json!({"total_count": 0});
    for (key, rest) in REACTIONS {
        let count = discussion
            .reactions
            .iter()
            .filter(|given| given.comment == comment && given.key == key)
            .count();
        counts[rest] = count.into();
        counts["total_count"] = (counts["total_count"].as_u64().unwrap_or(0) + count as u64).into();
    }
    counts
}

fn reaction_groups(discussion: &Discussion, comment: u64, login: &str) -> serde_json::Value {
    REACTIONS
        .iter()
        .map(|(key, _)| {
            let by: Vec<&str> = discussion
                .reactions
                .iter()
                .filter(|given| given.comment == comment && given.key == *key)
                .map(|given| given.by.as_str())
                .collect();
            serde_json::json!({
                "content": key,
                "viewerHasReacted": by.contains(&login),
                "reactors": {
                    "totalCount": by.len(),
                    "nodes": by.iter().map(|login| serde_json::json!({"login": login}))
                        .collect::<Vec<_>>(),
                },
            })
        })
        .collect()
}

fn thread_json(
    discussion: &Discussion,
    created: &[serde_json::Value],
    root: u64,
    login: &str,
) -> serde_json::Value {
    let by = discussion.resolved.get(&root);
    let replies = discussion
        .review_comments
        .iter()
        .filter(|comment| comment.id == root || comment.in_reply_to == Some(root))
        .map(|comment| comment.id)
        .chain(
            created
                .iter()
                .filter(|comment| comment["in_reply_to_id"] == root)
                .filter_map(|comment| comment["id"].as_u64()),
        );
    let comments: Vec<_> = replies
        .map(|id| {
            serde_json::json!({
                "fullDatabaseId": id.to_string(),
                "lastEditedAt": discussion.edited.contains(&id).then_some("2026-01-03T00:00:00Z"),
                "viewerCanReact": true,
                "reactionGroups": reaction_groups(discussion, id, login),
            })
        })
        .collect();
    serde_json::json!({
        "id": format!("PRRT_{root}"),
        "isResolved": by.is_some(),
        "resolvedBy": by.map(|login| serde_json::json!({"login": login})),
        "viewerCanResolve": by.is_none(),
        "viewerCanUnresolve": by.is_some(),
        "comments": {"nodes": comments},
    })
}

/// The documents the bundled provider sends, told apart by the fields they name.
fn route_graphql(inner: &mut Inner, request: &Received, unlocked: bool) -> Answer {
    if request.authorization.is_none() || !unlocked {
        return json_answer(
            401,
            serde_json::json!({"message": "This endpoint requires you to be authenticated."}),
        );
    }
    if let Some(status) = inner.graphql_failure {
        return json_answer(status, serde_json::json!({"message": "Server Error"}));
    }
    let Some(sent) = request.graphql() else {
        return json_answer(400, serde_json::json!({"message": "Problems parsing JSON"}));
    };
    let document = sent["query"].as_str().unwrap_or_default();
    let given = &sent["variables"];
    let login = inner.login;
    let node = |name: &str, prefix: &str| -> Option<u64> {
        given[name]
            .as_str()?
            .strip_prefix(prefix)?
            .trim_end_matches('=')
            .parse()
            .ok()
    };
    if document.starts_with("query") {
        if let Some(ids) = given["ids"].as_array() {
            let nodes: Vec<_> = ids
                .iter()
                .filter_map(|id| {
                    let number = id
                        .as_str()?
                        .strip_prefix("PRRC_")?
                        .trim_end_matches('=')
                        .parse()
                        .ok()?;
                    let discussion = inner.discussions.values().find(|discussion| {
                        discussion
                            .review_comments
                            .iter()
                            .any(|comment| comment.id == number)
                    })?;
                    Some(serde_json::json!({
                        "id": id,
                        "reactionGroups": reaction_groups(discussion, number, login),
                    }))
                })
                .collect();
            return json_answer(200, serde_json::json!({"data": {"nodes": nodes}}));
        }
        let key = (
            given["owner"].as_str().unwrap_or_default().to_owned(),
            given["repo"].as_str().unwrap_or_default().to_owned(),
            given["number"].as_u64().unwrap_or_default(),
        );
        if !inner.pulls.contains_key(&key) {
            return json_answer(
                200,
                serde_json::json!({"data": null, "errors": [{"type": "NOT_FOUND", "message": "Could not resolve to a PullRequest"}]}),
            );
        }
        let discussion = inner.discussions.get(&key).cloned().unwrap_or_default();
        let roots: Vec<u64> = discussion
            .review_comments
            .iter()
            .filter(|comment| comment.in_reply_to.is_none())
            .map(|comment| comment.id)
            .collect();
        let size = (given["threads"].as_u64().unwrap_or(100) as usize).min(inner.page_size);
        let start: usize = given["after"]
            .as_str()
            .and_then(|after| after.parse().ok())
            .unwrap_or(0);
        let end = (start + size).min(roots.len());
        let nodes: Vec<_> = roots[start.min(end)..end]
            .iter()
            .map(|root| thread_json(&discussion, &inner.created, *root, login))
            .collect();
        return json_answer(
            200,
            serde_json::json!({"data": {"repository": {"pullRequest": {
                "author": {"login": "ada"},
                "reviewThreads": {
                    "pageInfo": {"hasNextPage": end < roots.len(), "endCursor": end.to_string()},
                    "nodes": nodes,
                },
            }}}}),
        );
    }
    match inner.act {
        ActBehavior::Accept | ActBehavior::AcceptThenDrop => {}
        ActBehavior::Forbid => {
            return Answer {
                ..json_answer(
                    200,
                    serde_json::json!({"data": null, "errors": [{
                        "type": "FORBIDDEN",
                        "message": "Resource not accessible by personal access token",
                    }]}),
                )
            };
        }
        ActBehavior::Drop => {
            return Answer {
                hang_up: true,
                ..(404, "application/json", Vec::new()).into()
            };
        }
    }
    let created = inner.created.clone();
    let data = if let Some(root) = node("thread", "PRRT_") {
        let resolve = document.contains("{\n  resolveReviewThread(");
        let Some(discussion) = inner.discussions.values_mut().find(|discussion| {
            discussion
                .review_comments
                .iter()
                .any(|comment| comment.id == root)
        }) else {
            return not_found();
        };
        if resolve {
            discussion.resolved.insert(root, login.to_owned());
        } else {
            discussion.resolved.remove(&root);
        }
        let field = if resolve {
            "resolveReviewThread"
        } else {
            "unresolveReviewThread"
        };
        serde_json::json!({field: {"thread": thread_json(discussion, &created, root, login)}})
    } else if let Some(comment) = node("comment", "PRRC_") {
        let Some((key, _)) = REACTIONS
            .iter()
            .find(|(key, _)| given["reaction"] == *key)
            .copied()
        else {
            return not_found();
        };
        let Some(discussion) = inner.discussions.values_mut().find(|discussion| {
            discussion
                .review_comments
                .iter()
                .any(|held| held.id == comment)
        }) else {
            return not_found();
        };
        discussion
            .reactions
            .retain(|given| !(given.comment == comment && given.key == key && given.by == login));
        let add = document.contains("addReaction(");
        if add {
            discussion.reactions.push(GivenReaction {
                comment,
                key,
                by: login.to_owned(),
            });
        }
        let field = if add { "addReaction" } else { "removeReaction" };
        serde_json::json!({field: {"subject": {
            "id": comment_node(comment),
            "reactionGroups": reaction_groups(discussion, comment, login),
        }}})
    } else {
        return not_found();
    };
    Answer {
        hang_up: inner.act == ActBehavior::AcceptThenDrop,
        ..json_answer(200, serde_json::json!({"data": data}))
    }
}

/// Padded, as GitHub's older ids are.
fn comment_node(id: u64) -> String {
    format!("PRRC_{id}==")
}

fn comment_json(
    discussion: &Discussion,
    comment: &ReviewComment,
    owner: &str,
    repo: &str,
    number: u64,
) -> serde_json::Value {
    let start = discussion.starts.get(&comment.id);
    let mut value = serde_json::json!({
        "id": comment.id,
        "node_id": comment_node(comment.id),
        "start_line": start.filter(|_| comment.line.is_some()),
        "original_start_line": start,
        "start_side": start.map(|_| comment.side),
        "reactions": reaction_counts(discussion, comment.id),
        "path": comment.path,
        "line": comment.line,
        "original_line": comment.original_line,
        "side": comment.side,
        "commit_id": comment.commit,
        "original_commit_id": comment.original_commit,
        "subject_type": comment.subject,
        "user": {"login": comment.author},
        "body": comment.body,
        "created_at": comment.created_at,
        "html_url": format!(
            "https://github.com/{owner}/{repo}/pull/{number}#discussion_r{}",
            comment.id
        ),
    });
    if let Some(parent) = comment.in_reply_to {
        value["in_reply_to_id"] = parent.into();
    }
    value
}

fn route(inner: &mut Inner, request: &Received, host: &str) -> Answer {
    let path = request
        .target
        .split('?')
        .next()
        .unwrap_or_default()
        .to_owned();
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let authorized = request
        .authorization
        .as_deref()
        .is_some_and(|value| value.starts_with("Bearer "));
    let unlocked = match &inner.required_token {
        None => true,
        Some(token) => request.authorization.as_deref() == Some(format!("Bearer {token}").as_str()),
    };
    if request.method == "GET" && segments == ["user"] {
        return route_account(inner, request);
    }
    if request.method == "POST" && segments == ["graphql"] {
        return route_graphql(inner, request, unlocked);
    }
    if request.method == "POST" && segments.first() == Some(&"login") {
        return route_sign_in(inner, request, &segments);
    }
    if request.method == "GET" && segments == ["search", "issues"] {
        return route_search(inner, request, authorized);
    }
    if let ["repos", owner, repo, kind, number, rest @ ..] = segments.as_slice()
        && let Ok(number) = number.parse::<u64>()
        && inner
            .pulls
            .contains_key(&((*owner).to_owned(), (*repo).to_owned(), number))
        && matches!(
            (request.method.as_str(), *kind, rest),
            ("GET", "pulls", ["comments" | "reviews"])
                | ("GET", "issues", ["comments"])
                | ("POST", "pulls", ["comments", _, "replies"])
                | ("POST", "pulls", ["reviews"])
        )
    {
        if !unlocked {
            return hidden(inner).into();
        }
        let key = ((*owner).to_owned(), (*repo).to_owned(), number);
        let discussion = inner.discussions.get(&key).cloned().unwrap_or_default();
        if request.method == "GET"
            && matches!(
                (*kind, rest),
                ("pulls", ["comments" | "reviews"]) | ("issues", ["comments"])
            )
        {
            if let Some(status) = inner.discussion_failure {
                return json_answer(status, serde_json::json!({"message": "Server Error"}));
            }
            let delay = inner.delays.get(&number).copied().unwrap_or_default();
            if !delay.is_zero() {
                let mut answer =
                    route_discussion(inner, request, host, &discussion, owner, repo, number);
                answer.delay = delay;
                return answer;
            }
        }
        return route_discussion(inner, request, host, &discussion, owner, repo, number);
    }
    if request.method != "GET" {
        return not_found();
    }
    if segments.get(3) == Some(&"compare")
        && let Some(status) = inner.compare_failure
    {
        return json_answer(status, serde_json::json!({"message": "Server Error"}));
    }
    let mut answer: Answer = read_route(inner, request).into();
    if segments.get(3) == Some(&"contents") {
        answer.delay = inner.content_delay;
    }
    if segments.get(3) == Some(&"compare") {
        page_comparison(inner, request, host, &mut answer);
    } else if segments.get(3) == Some(&"pulls")
        && segments.get(5) == Some(&"commits")
        && answer.status == 200
        && let Ok(serde_json::Value::Array(items)) = serde_json::from_slice(&answer.body)
    {
        return page(inner, request, host, items);
    }
    answer
}

fn route_account(inner: &Inner, request: &Received) -> Answer {
    let token = request
        .authorization
        .as_deref()
        .and_then(|value| value.strip_prefix("Bearer "));
    let login = match token {
        Some(token) => match inner.accounts.get(token) {
            Some(login) => Some(login.as_str()),
            None if inner.required_token.as_deref() == Some(token) => Some(inner.login),
            None if inner.required_token.is_none() && inner.accounts.is_empty() => {
                Some(inner.login)
            }
            None => None,
        },
        None => None,
    };
    let mut answer = match (&inner.account_failure, login) {
        (Some((status, message)), _) => {
            json_answer(*status, serde_json::json!({"message": message}))
        }
        (None, Some(login)) => json_answer(200, serde_json::json!({"login": login, "id": 1})),
        (None, None) => json_answer(401, serde_json::json!({"message": "Bad credentials"})),
    };
    answer.delay = token
        .and_then(|token| inner.account_delays.get(token))
        .copied()
        .unwrap_or_default();
    answer
}

/// `@me` is nobody without credentials, so an anonymous search is refused.
/// GitHub answers a refusal with `200` and `error`.
fn route_sign_in(inner: &Inner, request: &Received, segments: &[&str]) -> Answer {
    let Some(sign_in) = &inner.sign_in else {
        return not_found();
    };
    let body = request.body.as_deref().unwrap_or_default();
    let has = |pair: &str| body.split('&').any(|field| field == pair);
    match segments {
        ["login", "device", "code"] => json_answer(
            200,
            serde_json::json!({
                "device_code": "standin-device-code",
                "user_code": SIGN_IN_CODE,
                "verification_uri": "https://github.com/login/device",
                "expires_in": 900,
                "interval": 1,
            }),
        ),
        ["login", "oauth", "access_token"] if !has("device_code=standin-device-code") => {
            json_answer(200, serde_json::json!({"error": "incorrect_device_code"}))
        }
        ["login", "oauth", "access_token"] => match sign_in.state {
            SignInState::Pending => {
                json_answer(200, serde_json::json!({"error": "authorization_pending"}))
            }
            SignInState::Denied => json_answer(200, serde_json::json!({"error": "access_denied"})),
            SignInState::Expired => json_answer(200, serde_json::json!({"error": "expired_token"})),
            SignInState::Approved => json_answer(
                200,
                serde_json::json!({
                    "access_token": sign_in.token,
                    "token_type": "bearer",
                    "scope": "repo",
                }),
            ),
        },
        _ => not_found(),
    }
}

fn route_search(inner: &Inner, request: &Received, authorized: bool) -> Answer {
    if !authorized {
        return json_answer(
            401,
            serde_json::json!({"message": "Requires authentication"}),
        );
    }
    if let Some(status) = inner.waiting_failure {
        return json_answer(status, serde_json::json!({"message": "Server Error"}));
    }
    let query = request
        .target
        .split_once("?q=")
        .map(|(_, rest)| rest.split('&').next().unwrap_or_default())
        .unwrap_or_default();
    let query = percent_decode(query);
    let repository = query
        .split_whitespace()
        .find_map(|word| word.strip_prefix("repo:"))
        .and_then(|name| name.split_once('/'))
        .map(|(owner, repo)| (owner.to_owned(), repo.to_owned()))
        .unwrap_or_default();
    let items: Vec<serde_json::Value> = inner
        .waiting
        .get(&repository)
        .map(|waiting| {
            waiting
                .iter()
                .map(|pull| {
                    serde_json::json!({
                        "number": pull.number,
                        "title": pull.title,
                        "user": {"login": pull.author},
                        "html_url": format!(
                            "https://github.com/{}/{}/pull/{}",
                            repository.0, repository.1, pull.number
                        ),
                        "pull_request": {},
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut answer = json_answer(
        200,
        serde_json::json!({
            "total_count": items.len(),
            "incomplete_results": inner.waiting_is_incomplete,
            "items": items,
        }),
    );
    answer.delay = inner
        .waiting_delays
        .get(&repository)
        .copied()
        .unwrap_or_default();
    answer
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[index + 1..index + 3], 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn route_discussion(
    inner: &mut Inner,
    request: &Received,
    host: &str,
    discussion: &Discussion,
    owner: &str,
    repo: &str,
    number: u64,
) -> Answer {
    let authorized = request
        .authorization
        .as_deref()
        .is_some_and(|value| value.starts_with("Bearer "));
    let path = request
        .target
        .split('?')
        .next()
        .unwrap_or_default()
        .to_owned();
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    {
        let kind = segments[3];
        let rest = &segments[5..];
        match (request.method.as_str(), kind, rest) {
            ("GET", "pulls", ["comments"]) => {
                let items = discussion
                    .review_comments
                    .iter()
                    .map(|comment| comment_json(discussion, comment, owner, repo, number))
                    .chain(inner.created.iter().cloned())
                    .collect();
                return page(inner, request, host, items);
            }
            ("GET", "issues", ["comments"]) => {
                let items = discussion
                    .conversation
                    .iter()
                    .map(|comment| {
                        serde_json::json!({
                            "id": comment.id,
                            "user": {"login": comment.author},
                            "body": comment.body,
                            "created_at": comment.created_at,
                            "html_url": format!("https://github.com/{owner}/{repo}/pull/{number}#issuecomment-{}", comment.id),
                        })
                    })
                    .collect();
                return page(inner, request, host, items);
            }
            ("GET", "pulls", ["reviews"]) => {
                let items = discussion
                    .reviews
                    .iter()
                    .map(|review| {
                        serde_json::json!({
                            "id": review.id,
                            "user": {"login": review.author},
                            "state": review.state,
                            "body": review.body,
                            "submitted_at": review.submitted_at,
                            "html_url": format!("https://github.com/{owner}/{repo}/pull/{number}#pullrequestreview-{}", review.id),
                        })
                    })
                    .collect();
                return page(inner, request, host, items);
            }
            ("POST", "pulls", ["reviews"]) => {
                if !authorized {
                    return json_answer(
                        401,
                        serde_json::json!({"message": "Requires authentication"}),
                    );
                }
                match inner.review {
                    ReplyBehavior::Drop => {
                        let hold = inner.review_hold.take();
                        return Answer {
                            hang_up: true,
                            hold,
                            ..(404, "application/json", Vec::new()).into()
                        };
                    }
                    ReplyBehavior::Hold => {
                        return Answer {
                            hang_up: true,
                            delay: Duration::from_secs(30),
                            ..(404, "application/json", Vec::new()).into()
                        };
                    }
                    ReplyBehavior::Reject(status) => {
                        let message = inner.review_message.clone().unwrap_or_else(|| {
                            match status {
                                403 => "Resource not accessible by personal access token",
                                404 => "Not Found",
                                422 => "Unprocessable Entity",
                                _ => "Server Error",
                            }
                            .to_owned()
                        });
                        return json_answer(status, serde_json::json!({"message": message}));
                    }
                    ReplyBehavior::Accept | ReplyBehavior::AcceptThenDrop => {}
                }
                let sent: serde_json::Value = request
                    .body
                    .as_deref()
                    .and_then(|body| serde_json::from_str(body).ok())
                    .unwrap_or_default();
                let id = 7_000 + inner.created_reviews;
                inner.created_reviews += 1;
                let hold = inner.review_hold.take();
                return Answer {
                    hold,
                    ..json_answer(
                        200,
                        serde_json::json!({
                            "id": id,
                            "user": {"login": inner.login},
                            "body": sent["body"],
                            "state": match sent["event"].as_str() {
                                Some("APPROVE") => "APPROVED",
                                Some("REQUEST_CHANGES") => "CHANGES_REQUESTED",
                                _ => "COMMENTED",
                            },
                            "commit_id": sent["commit_id"],
                            "html_url": format!(
                                "https://github.com/{owner}/{repo}/pull/{number}#pullrequestreview-{id}"
                            ),
                        }),
                    )
                };
            }
            ("POST", "pulls", ["comments", root, "replies"]) => {
                if !authorized {
                    return json_answer(
                        401,
                        serde_json::json!({"message": "Requires authentication"}),
                    );
                }
                match inner.reply {
                    ReplyBehavior::Drop => {
                        return Answer {
                            hang_up: true,
                            ..(404, "application/json", Vec::new()).into()
                        };
                    }
                    ReplyBehavior::Hold => {
                        return Answer {
                            hang_up: true,
                            delay: Duration::from_secs(30),
                            ..(404, "application/json", Vec::new()).into()
                        };
                    }
                    ReplyBehavior::Reject(status) => {
                        let message = match status {
                            403 => "Resource not accessible by personal access token",
                            404 => "Not Found",
                            422 => "Validation Failed",
                            _ => "Server Error",
                        };
                        return json_answer(status, serde_json::json!({"message": message}));
                    }
                    ReplyBehavior::Accept | ReplyBehavior::AcceptThenDrop => {}
                }
                let hang_up = inner.reply == ReplyBehavior::AcceptThenDrop;
                let Some(root_id) = root.parse::<u64>().ok().filter(|root| {
                    discussion
                        .review_comments
                        .iter()
                        .any(|comment| comment.id == *root && comment.in_reply_to.is_none())
                }) else {
                    return not_found();
                };
                let sent: serde_json::Value = request
                    .body
                    .as_deref()
                    .and_then(|body| serde_json::from_str(body).ok())
                    .unwrap_or_default();
                let body = sent["body"].as_str().unwrap_or_default();
                let id = 9_000 + inner.created.len() as u64;
                let root_comment = discussion
                    .review_comments
                    .iter()
                    .find(|comment| comment.id == root_id)
                    .expect("the root exists");
                let created = serde_json::json!({
                    "id": id,
                    "node_id": comment_node(id),
                    "in_reply_to_id": root_id,
                    "path": root_comment.path,
                    "line": root_comment.line,
                    "original_line": root_comment.original_line,
                    "side": root_comment.side,
                    "commit_id": root_comment.commit,
                    "original_commit_id": root_comment.original_commit,
                    "subject_type": root_comment.subject,
                    "user": {"login": inner.login},
                    "body": body,
                    "created_at": "2026-02-03T04:05:06Z",
                    "html_url": format!("https://github.com/{owner}/{repo}/pull/{number}#discussion_r{id}"),
                });
                inner.created.push(created.clone());
                return Answer {
                    hang_up,
                    ..json_answer(201, created)
                };
            }
            _ => {}
        }
    }
    not_found()
}
