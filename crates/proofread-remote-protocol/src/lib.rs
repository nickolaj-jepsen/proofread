use std::io::{self, BufRead, Read as _, Write};
use std::path::PathBuf;

use proofread_comparison::{BranchComparison, Content, FileId, PinnedRevision};
use proofread_git::{
    BranchRequest, BranchTips, CommitDescription, CommitHolding, CommitReview, ComparisonBase,
    FetchOutcome, FileHistoryPage, FileHistoryPath, HistoryPage, HistorySearch, HistorySearchPage,
    NavigationCatalog, Nearby, NewSince, Problem, RefTip, RemoteAddress, RepositoryOpen,
};
use proofread_language::{Ask, Progress, Source};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The version of this protocol. A change to a message's shape raises it.
pub const PROTOCOL_VERSION: u32 = 7;

/// The build of a helper that is not run from a file of its own, such as
/// `proofread_remote::serve` on a thread in this process: the package version
/// and the protocol.
pub const BUILD_ID: &str = concat!(env!("CARGO_PKG_VERSION"), "-p7");

/// The hash names a build; it is not a check against tampering: whoever can
/// write the host's cache folder already runs as its user.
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

/// A comparison's text side may be 512 KiB and is escaped in JSON, so the cap
/// leaves room for several of them in one answer.
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

pub const MAX_HIDDEN_REFS: usize = 4096;

pub const MAX_HOLDING_BRANCHES: usize = 256;

pub const MAX_REF_NAME_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    #[serde(deserialize_with = "shell_neutral_build")]
    pub build: String,
}

pub const MAX_BUILD_BYTES: usize = 128;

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
    pub fn current() -> Self {
        Self::new(BUILD_ID)
    }

    pub fn new(build: impl Into<String>) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            build: build.into(),
        }
    }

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

pub type RequestId = u64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Request {
    Open {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
    },
    ReadHistoryAt {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        target: Option<String>,
        #[serde(default)]
        hidden_names: Vec<String>,
        #[serde(default)]
        hidden_prefixes: Vec<String>,
        after: Option<String>,
        limit: usize,
    },
    /// One part of a search, over the commits [`Request::ReadHistoryAt`]
    /// reads with the same `target` and hidden refs.
    SearchHistory {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        target: Option<String>,
        hidden_names: Vec<String>,
        hidden_prefixes: Vec<String>,
        search: HistorySearch,
        after: Option<String>,
        limit: usize,
    },
    NewSince {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        was: String,
        tip: String,
    },
    CountFiles {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        commits: Vec<String>,
    },
    CommitHolding {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        commit: String,
        branches: Vec<RefTip>,
        #[serde(default)]
        default: Option<RefTip>,
    },
    CommitsBetween {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        base: String,
        tip: String,
    },
    Nearby {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
    },
    ReadNavigation {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
    },
    DescribeCommit {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        oid: String,
    },
    ReadCommitBased {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        oid: String,
        base: ComparisonBase,
    },
    ReadFileHistory {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        file: FileHistoryPath,
        after: Option<String>,
        limit: usize,
    },
    PinRevision {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        revision: String,
    },
    CheckBranchTips {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        base: PinnedRevision,
        head: PinnedRevision,
    },
    ReadBranchComparison {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        request: BranchRequest,
    },
    ReadRemotes {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
    },
    Fetch {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        #[serde(default)]
        remote: Option<String>,
    },
    ReadSide {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        review: SideReview,
        file: FileId,
        side: ReviewSide,
        #[serde(default)]
        blob: Option<SideBlob>,
    },
    /// Answered at once with how far it has come, so it is sent again until it
    /// is done.
    AskLanguage {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        ask: Ask,
    },
    /// The text of one file of a tree object.
    ReadTreeFile {
        #[serde(with = "proofread_git::wire_path")]
        path: PathBuf,
        tree: String,
        file: String,
    },
    /// The text of a file that an answer to [`Request::AskLanguage`] named
    /// outside the tree.
    ReadOutside {
        source: Source,
    },
    StopLanguages {
        repository: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideBlob {
    pub id: String,
    pub mode: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SideReview {
    Commit { oid: String, base: ComparisonBase },
    Branch { request: BranchRequest },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewSide {
    Original,
    Modified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Answer {
    Open(RepositoryOpen),
    History(Result<HistoryPage, Problem>),
    HistorySearch(Result<HistorySearchPage, Problem>),
    NewSince(Result<NewSince, Problem>),
    FileCounts(Result<Vec<Option<usize>>, Problem>),
    CommitHolding(Result<CommitHolding, Problem>),
    CommitsBetween(Result<usize, Problem>),
    Nearby(Option<Nearby>),
    Navigation(Result<NavigationCatalog, Problem>),
    Commit(Result<CommitDescription, Problem>),
    CommitReview(Result<CommitReview, Problem>),
    FileHistory(Result<FileHistoryPage, Problem>),
    Pinned(Result<PinnedRevision, Problem>),
    Tips(Result<BranchTips, Problem>),
    Branch(Result<BranchComparison, Problem>),
    Remotes(Vec<RemoteAddress>),
    Fetch(FetchOutcome),
    Side(Result<Content, Problem>),
    Language(Result<Progress, Problem>),
    /// To [`Request::ReadTreeFile`] and [`Request::ReadOutside`].
    SourceText(Result<String, Problem>),
    LanguagesStopped,
    Refused(#[serde(deserialize_with = "truncated_reason")] String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestFrame {
    pub id: RequestId,
    pub request: Request,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerFrame {
    pub id: RequestId,
    pub answer: Answer,
}

#[derive(Deserialize)]
pub struct FrameId {
    pub id: RequestId,
}

#[derive(Debug)]
pub enum FrameError {
    Io(io::Error),
    TooLarge,
    Truncated,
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

pub fn encode_frame(message: &impl Serialize) -> Result<Vec<u8>, FrameError> {
    let mut line = serde_json::to_vec(message).map_err(FrameError::Malformed)?;
    if line.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge);
    }
    line.push(b'\n');
    Ok(line)
}

pub fn write_frame(writer: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let line = encode_frame(message).map_err(|error| match error {
        FrameError::Io(error) => error,
        other => io::Error::new(io::ErrorKind::InvalidInput, other.to_string()),
    })?;
    writer.write_all(&line)?;
    writer.flush()
}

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
