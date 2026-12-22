use std::ops::Range;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Language {
    Rust,
    TypeScript,
    Python,
    Go,
}

impl Language {
    pub const ALL: [Self; 4] = [Self::Rust, Self::TypeScript, Self::Python, Self::Go];

    /// The language of a file by its name, for those a server is known for.
    pub fn of_path(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next()?;
        let (stem, extension) = name.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }
        match extension {
            "rs" => Some(Self::Rust),
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Some(Self::TypeScript),
            "py" | "pyi" => Some(Self::Python),
            "go" => Some(Self::Go),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::TypeScript => "TypeScript and JavaScript",
            Self::Python => "Python",
            Self::Go => "Go",
        }
    }

    /// Its name in saved settings.
    pub fn token(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "typescript",
            Self::Python => "python",
            Self::Go => "go",
        }
    }
}

/// A name in a file of the tree: the file's path in it, the one-based line and
/// the bytes before the name on that line.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Place {
    pub path: String,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Question {
    Definition(Place),
    Uses(Place),
}

impl Question {
    pub fn place(&self) -> &Place {
        match self {
            Self::Definition(place) | Self::Uses(place) => place,
        }
    }
}

/// Which file something was found in.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Source {
    /// Its path in the tree.
    Tree(String),
    /// A file of a dependency or of the language itself, on the disk of the
    /// computer the server ran on.
    Outside {
        /// What it is called for a reader: `serde 1.0.219/src/lib.rs`.
        label: String,
        path: PathBuf,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub source: Source,
    /// One-based.
    pub line: usize,
    /// The bytes of `text` that are the name.
    pub name: Range<usize>,
    /// The line, cut when it is very long.
    pub text: String,
    pub is_test: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Definition {
    pub found: Found,
    /// The one-based number of the first line of `excerpt`.
    pub first_line: usize,
    pub excerpt: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    /// More than one when the server does not know which it is.
    Definitions(Vec<Definition>),
    Uses {
        uses: Vec<Found>,
        /// How many more there are than are listed.
        left_out: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    WritingFiles,
    Starting,
    /// With how much of it is done, in percent, when the server says so.
    Indexing(Option<u8>),
    Asking,
}

/// How far a question has come. An answer is only given once the server has
/// read the whole tree: before that it leaves things out without saying so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Progress {
    Working(Stage),
    Done {
        answer: Answer,
        /// What the answer may miss, a sentence each.
        notes: Vec<String>,
    },
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Failure {
    /// There is no server for the language, with what was looked for.
    NoServer { language: Language, sought: String },
    /// This code may only be read in a sandbox, and there is none.
    NoSandbox,
    /// In a sentence.
    Other(String),
}
