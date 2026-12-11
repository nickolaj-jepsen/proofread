//! The protocol between Proofread and its helper on another host.
//!
//! The helper, `proofread-remote`, runs the same `proofread-git` reads the app
//! runs locally and sends back their results. The two talk over the helper's
//! stdin and stdout, which ssh carries:
//!
//! * One JSON message per line ([`write_frame`], [`read_frame`]). A line longer
//!   than [`MAX_FRAME_BYTES`] is refused before it is read into memory.
//! * Each side's first message is a [`Hello`]: the protocol version and the
//!   build. Both must match ([`Hello::check`]), or the connection ends with a
//!   problem that names both.
//! * Then the app sends [`RequestFrame`]s and the helper answers each with an
//!   [`AnswerFrame`] carrying the same id. Answers may arrive in any order.
//!
//! Every read argument, the repository path included, travels inside a
//! message, never on the command line that starts the helper.

use std::io::{self, BufRead, Read as _, Write};
use std::path::PathBuf;

use proofread_comparison::{BranchComparison, Content, FileId, PinnedRevision};
use proofread_git::{
    BranchRequest, BranchTips, CommitDescription, CommitHolding, CommitReview, ComparisonBase,
    FileHistoryPage, FileHistoryPath, HistoryPage, NavigationCatalog, Nearby, NewSince, Problem,
    RefTip, RemoteAddress, RepositoryOpen,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The version of this protocol. A change to a message's shape raises it.
pub const PROTOCOL_VERSION: u32 = 2;

/// The build of a helper that is not run from a file of its own, such as
/// `proofread_remote::serve` on a thread in this process: the package version
/// and the protocol. A helper run from a file names itself by [`build_id`]
/// instead.
pub const BUILD_ID: &str = concat!(env!("CARGO_PKG_VERSION"), "-p2");

/// The build id of the helper binary read from `helper`: the package version
/// and a 64-bit FNV-1a hash of the file's bytes, as `0.1.0-0123456789abcdef`.
///
/// Both sides compute it: the app of the file it installs, and the helper of
/// its own executable, for its [`Hello`]. Two builds of one version, such as
/// the static helper and a development one, so get different ids, and a host
/// never keeps running a stale helper under a current name. The hash names a
/// build; it is not a check against tampering: whoever can write the host's
/// cache folder already runs as its user.
pub fn build_id(mut helper: impl io::Read) -> io::Result<String> {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = match helper.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        for byte in &buffer[..read] {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(PRIME);
        }
    }
    Ok(format!("{}-{hash:016x}", env!("CARGO_PKG_VERSION")))
}

/// The longest line either side reads, in bytes.
///
/// A comparison's text side may be 512 KiB and is escaped in JSON, so the cap
/// leaves room for several of them in one answer.
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// The most hidden ref names, and the most hidden ref prefixes, one request
/// may carry.
///
/// A reviewer hides as many refs as a repository has, which is far fewer; a
/// list beyond the bound is refused rather than walked, so a peer cannot make
/// the helper spend a read on it.
pub const MAX_HIDDEN_REFS: usize = 4096;

/// The most branches one holding request may name.
///
/// Each named branch costs the helper a graph walk, and a menu asks about the
/// repository's branches: an app that has more asks in batches of this many,
/// so one request neither walks an unbounded graph nor needs a frame past the
/// bound.
pub const MAX_HOLDING_BRANCHES: usize = 256;

/// The longest ref name or prefix a request may hide.
pub const MAX_REF_NAME_BYTES: usize = 1024;

/// The first message each side sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`PROTOCOL_VERSION`] of the side that sent it.
    pub protocol: u32,
    /// The helper's build: [`build_id`] of its file, or [`BUILD_ID`]. A peer's
    /// is at most [`MAX_BUILD_BYTES`] of letters, digits and `.`, `-`, `_`, `+`.
    #[serde(deserialize_with = "shell_neutral_build")]
    pub build: String,
}

/// The longest build id a peer may name.
pub const MAX_BUILD_BYTES: usize = 128;

/// The longest reason a refusal keeps, in bytes: it is shown to the reviewer.
pub const MAX_REFUSAL_BYTES: usize = 1024;

fn shell_neutral_build<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let build = String::deserialize(deserializer)?;
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+');
    if build.len() > MAX_BUILD_BYTES || !build.chars().all(allowed) {
        return Err(serde::de::Error::custom(format!(
            "a build id of at most {MAX_BUILD_BYTES} letters, digits and . - _ +"
        )));
    }
    Ok(build)
}

fn truncated_reason<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let mut reason = String::deserialize(deserializer)?;
    if reason.len() > MAX_REFUSAL_BYTES {
        let mut end = MAX_REFUSAL_BYTES;
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        reason.truncate(end);
        reason.push('…');
    }
    Ok(reason)
}

impl Hello {
    /// The hello of a helper that is not run from a file: [`BUILD_ID`].
    pub fn current() -> Self {
        Self::new(BUILD_ID)
    }

    /// The hello of the helper build `build`, at this protocol.
    pub fn new(build: impl Into<String>) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            build: build.into(),
        }
    }

    /// Whether the peer that sent this hello is the build `ours` names: the
    /// app sends the build it expects, and the helper its own.
    pub fn check(&self, ours: &Hello) -> Result<(), String> {
        if self == ours {
            return Ok(());
        }
        Err(format!(
            "The helper is version {} (protocol {}), and Proofread expects {} (protocol {}).",
            self.build, self.protocol, ours.build, ours.protocol
        ))
    }
}

/// A request's id, unique among the requests in flight on one connection.
pub type RequestId = u64;

/// One read the app asks of the helper. Each names the repository by its path
/// on the helper's host and mirrors one `proofread_git` function.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Request {
    /// `proofread_git::open`.
    Open {
        /// The directory to open.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
    },
    /// `proofread_git::read_history_at`.
    ReadHistoryAt {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The full ref name to walk from ([`proofread_git::HistoryScope::Ref`]),
        /// or none for the visible graph.
        target: Option<String>,
        /// The refs the reviewer hid by their full name, for the visible graph
        /// ([`proofread_git::HistoryScope::Visible`]).
        #[serde(default)]
        hidden_names: Vec<String>,
        /// The prefixes that hide every ref under them, for the visible graph.
        #[serde(default)]
        hidden_prefixes: Vec<String>,
        /// The last commit of the previous page.
        after: Option<String>,
        /// How many commits to read.
        limit: usize,
    },
    /// `proofread_git::read_new_since`.
    NewSince {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The head of the earlier review.
        was: String,
        /// The branch's tip now.
        tip: String,
    },
    /// `proofread_git::read_commit_holding`.
    CommitHolding {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The full commit id.
        commit: String,
        /// The branches to look in, as the app read them.
        branches: Vec<RefTip>,
        /// The branch a review is measured against, when the app knows it.
        #[serde(default)]
        default: Option<RefTip>,
    },
    /// `proofread_git::commits_between`.
    CommitsBetween {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The full id the count starts from.
        base: String,
        /// The full id the count reaches.
        tip: String,
    },
    /// `proofread_git::nearby`.
    Nearby {
        /// The folder that is not a repository.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
    },
    /// `proofread_git::read_navigation`.
    ReadNavigation {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
    },
    /// `proofread_git::describe_commit`.
    DescribeCommit {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The full commit id.
        oid: String,
    },
    /// `proofread_git::read_commit_based`.
    ReadCommitBased {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The full commit id.
        oid: String,
        /// The baseline the commit is compared with.
        base: ComparisonBase,
    },
    /// `proofread_git::read_file_history_after` (`after: None` is
    /// `read_file_history`).
    ReadFileHistory {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The file followed.
        file: FileHistoryPath,
        /// The last commit of the previous page.
        after: Option<String>,
        /// How many commits to read.
        limit: usize,
    },
    /// `proofread_git::pin_revision`.
    PinRevision {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The revision to resolve.
        revision: String,
    },
    /// `proofread_git::check_branch_tips`.
    CheckBranchTips {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The target as it was pinned.
        base: PinnedRevision,
        /// The feature as it was pinned.
        head: PinnedRevision,
    },
    /// `proofread_git::read_branch_comparison`.
    ReadBranchComparison {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The two revisions and the mode.
        request: BranchRequest,
    },
    /// `proofread_git::read_remotes`.
    ReadRemotes {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
    },
    /// One side of one file of a commit or branch review, read again by
    /// itself: a review's answer leaves the sides past the helper's budget
    /// unloaded, and this is how one is read when its file is opened.
    ReadSide {
        /// The repository's directory.
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        /// The review the file belongs to, as it was asked for.
        review: SideReview,
        /// The file, by its identity in that review's comparison.
        file: FileId,
        /// Which side of the file.
        side: ReviewSide,
        /// The side's object as the review stated it, when it did: the helper
        /// then reads that object alone, not the whole review again.
        #[serde(default)]
        blob: Option<SideBlob>,
    },
}

/// The object a side holds, as the review's answer stated it
/// (`proofread_comparison::SideFacts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideBlob {
    /// The object id.
    pub id: String,
    /// The mode it is stored with, when the review said.
    pub mode: Option<String>,
}

/// The review a [`Request::ReadSide`] reads a side of: the same arguments the
/// review was read with, so the side is the one that review left unloaded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SideReview {
    /// A commit against a baseline.
    Commit {
        /// The full commit id.
        oid: String,
        /// The baseline the commit is compared with.
        base: ComparisonBase,
    },
    /// A branch comparison.
    Branch {
        /// The two revisions and the mode.
        request: BranchRequest,
    },
}

/// Which side of a file [`Request::ReadSide`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewSide {
    /// The side the comparison is read from.
    Original,
    /// The side the comparison is read to.
    Modified,
}

/// The helper's answer to one [`Request`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Answer {
    /// The answer to [`Request::Open`].
    Open(RepositoryOpen),
    /// The answer to [`Request::ReadHistoryAt`].
    History(Result<HistoryPage, Problem>),
    /// The answer to [`Request::NewSince`].
    NewSince(Result<NewSince, Problem>),
    /// The answer to [`Request::CommitHolding`].
    CommitHolding(Result<CommitHolding, Problem>),
    /// The answer to [`Request::CommitsBetween`].
    CommitsBetween(Result<usize, Problem>),
    /// The answer to [`Request::Nearby`].
    Nearby(Option<Nearby>),
    /// The answer to [`Request::ReadNavigation`].
    Navigation(Result<NavigationCatalog, Problem>),
    /// The answer to [`Request::DescribeCommit`].
    Commit(Result<CommitDescription, Problem>),
    /// The answer to [`Request::ReadCommitBased`].
    CommitReview(Result<CommitReview, Problem>),
    /// The answer to [`Request::ReadFileHistory`].
    FileHistory(Result<FileHistoryPage, Problem>),
    /// The answer to [`Request::PinRevision`].
    Pinned(Result<PinnedRevision, Problem>),
    /// The answer to [`Request::CheckBranchTips`].
    Tips(Result<BranchTips, Problem>),
    /// The answer to [`Request::ReadBranchComparison`].
    Branch(Result<BranchComparison, Problem>),
    /// The answer to [`Request::ReadRemotes`].
    Remotes(Vec<RemoteAddress>),
    /// The answer to [`Request::ReadSide`]: the side's content, within the
    /// bounds every content is read under.
    Side(Result<Content, Problem>),
    /// The helper could not read the request, and says why. A reason longer
    /// than [`MAX_REFUSAL_BYTES`] is cut when it is read.
    Refused(#[serde(deserialize_with = "truncated_reason")] String),
}

/// A request and its id, as the app sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestFrame {
    /// The id its answer carries back.
    pub id: RequestId,
    /// What is asked.
    pub request: Request,
}

/// An answer and the id of the request it answers, as the helper sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerFrame {
    /// The id of the request this answers.
    pub id: RequestId,
    /// The answer.
    pub answer: Answer,
}

/// Only the id of a frame, read from one whose body could not be: its request
/// can still be answered, or its caller told, instead of waiting.
#[derive(Deserialize)]
pub struct FrameId {
    /// The id the frame carried.
    pub id: RequestId,
}

/// Why a frame could not be read.
#[derive(Debug)]
pub enum FrameError {
    /// The stream failed.
    Io(io::Error),
    /// The line is longer than [`MAX_FRAME_BYTES`].
    TooLarge,
    /// The stream ended inside a line.
    Truncated,
    /// The line is not the message expected.
    Malformed(serde_json::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "the connection failed: {error}"),
            Self::TooLarge => write!(
                formatter,
                "a message is larger than {} MiB",
                MAX_FRAME_BYTES / (1024 * 1024)
            ),
            Self::Truncated => formatter.write_str("the connection ended inside a message"),
            Self::Malformed(error) => write!(formatter, "a message could not be read: {error}"),
        }
    }
}

/// One message as a line, newline included, or [`FrameError::TooLarge`] when
/// the peer would refuse to read it.
pub fn encode_frame(message: &impl Serialize) -> Result<Vec<u8>, FrameError> {
    let mut line = serde_json::to_vec(message).map_err(FrameError::Malformed)?;
    if line.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge);
    }
    line.push(b'\n');
    Ok(line)
}

/// Write one message as a line, and flush it.
pub fn write_frame(writer: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let line = encode_frame(message).map_err(|error| match error {
        FrameError::Io(error) => error,
        other => io::Error::new(io::ErrorKind::InvalidInput, other.to_string()),
    })?;
    writer.write_all(&line)?;
    writer.flush()
}

/// Read one line, at most [`MAX_FRAME_BYTES`] long, without its newline.
/// `None` when the stream ended between lines.
pub fn read_line(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>, FrameError> {
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take(MAX_FRAME_BYTES as u64 + 1)
        .read_until(b'\n', &mut line)
        .map_err(FrameError::Io)?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err(if line.len() > MAX_FRAME_BYTES {
            FrameError::TooLarge
        } else {
            FrameError::Truncated
        });
    }
    line.pop();
    Ok(Some(line))
}

/// Read one message: [`read_line`], then decode it.
pub fn read_frame<T: DeserializeOwned>(reader: &mut impl BufRead) -> Result<Option<T>, FrameError> {
    match read_line(reader)? {
        None => Ok(None),
        Some(line) => serde_json::from_slice(&line)
            .map(Some)
            .map_err(FrameError::Malformed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_over_the_cap_is_refused_and_a_cut_line_is_truncated() {
        let mut long = vec![b'x'; MAX_FRAME_BYTES + 1];
        long.push(b'\n');
        assert!(matches!(
            read_line(&mut long.as_slice()),
            Err(FrameError::TooLarge)
        ));
        assert!(matches!(
            read_line(&mut &b"{\"id\":1"[..]),
            Err(FrameError::Truncated)
        ));
        assert!(matches!(read_line(&mut &b""[..]), Ok(None)));
    }

    #[test]
    fn a_hostile_build_or_refusal_is_bounded_when_read() {
        let long = format!("{{\"protocol\":1,\"build\":\"{}\"}}", "a".repeat(129));
        assert!(serde_json::from_str::<Hello>(&long).is_err());
        let shell = r#"{"protocol":1,"build":"x; rm -rf ~"}"#;
        assert!(serde_json::from_str::<Hello>(shell).is_err());
        let fine = format!("{{\"protocol\":1,\"build\":\"{}\"}}", "a".repeat(128));
        assert!(serde_json::from_str::<Hello>(&fine).is_ok());
        let refusal = format!("{{\"Refused\":\"{}\"}}", "é".repeat(MAX_REFUSAL_BYTES));
        let Answer::Refused(reason) = serde_json::from_str(&refusal).expect("decodes") else {
            panic!("a refusal");
        };
        assert!(
            reason.len() <= MAX_REFUSAL_BYTES + '…'.len_utf8(),
            "{}",
            reason.len()
        );
        assert!(reason.ends_with('…'));
    }

    #[test]
    fn another_build_is_named_in_the_problem() {
        let other = Hello {
            protocol: PROTOCOL_VERSION + 1,
            build: "0.0.0-p9".to_owned(),
        };
        let problem = other
            .check(&Hello::current())
            .expect_err("another protocol is refused");
        assert!(problem.contains("0.0.0-p9"), "{problem}");
        assert_eq!(Hello::current().check(&Hello::current()), Ok(()));
        let installed = Hello::new("0.1.0-0123456789abcdef");
        assert!(Hello::current().check(&installed).is_err());
    }

    #[test]
    fn a_build_id_names_the_bytes_of_the_helper() {
        let one = build_id(&b"one helper"[..]).expect("an id");
        assert_eq!(one, build_id(&b"one helper"[..]).expect("an id"));
        assert_ne!(one, build_id(&b"another helper"[..]).expect("an id"));
        let (version, hash) = one.rsplit_once('-').expect("a version and a hash");
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        assert_eq!(hash.len(), 16);
        // FNV-1a's own test vector: the empty input hashes to its offset.
        assert!(
            build_id(&b""[..])
                .expect("an id")
                .ends_with("-cbf29ce484222325")
        );
    }
}
