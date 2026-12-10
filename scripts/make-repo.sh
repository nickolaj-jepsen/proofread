#!/usr/bin/env bash
# Build a throwaway repository holding the boards' sample review: branch
# `review-keyed-store` into `main`, the files board E2 lists.
set -euo pipefail
# Run under a clean environment: none of the caller's git config, hooks, signing,
# display or D-Bus reaches the commits.
if [ "${PROOFREAD_MAKE_REPO_CLEAN:-}" != 1 ]; then
  exec env -i PROOFREAD_MAKE_REPO_CLEAN=1 PATH="$PATH" HOME=/nonexistent LANG=C.UTF-8 \
    GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null bash "${BASH_SOURCE[0]}" "$@"
fi
repo=$1
rm -rf "$repo"; mkdir -p "$repo"; cd "$repo"
git init -q -b main
git config user.name "Mira K"; git config user.email mira@example.invalid
mkdir -p crates/proofread-review/src crates/proofread/src crates/proofread/tests
cat > crates/proofread/src/drafts.rs <<'R'
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::key::ReviewKey;
use crate::Draft;

/// Where drafts live: one file per review, under the state directory.
pub struct DraftStore {
    dir: PathBuf,
}

impl DraftStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// An unreadable draft file is treated as an empty draft.
    pub fn load(&self, key: &ReviewKey) -> Draft {
        let path = self.dir.join(format!("{}.json", key.digest()));
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(_) => Draft::default(),
        }
    }

    pub fn save(&self, key: &ReviewKey, draft: &Draft) -> io::Result<()> {
        let path = self.dir.join(format!("{}.json", key.digest()));
        write_atomic(&path, &serde_json::to_vec_pretty(draft)?)
    }
}

fn write_atomic(path: &PathBuf, bytes: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path)
}
R
cat > crates/proofread/src/coverage.rs <<'R'
use std::collections::BTreeSet;

/// Which files the reviewer has marked reviewed.
#[derive(Default)]
pub struct Coverage {
    reviewed: BTreeSet<String>,
}

impl Coverage {
    pub fn mark(&mut self, path: &str) {
        self.reviewed.insert(path.to_owned());
    }

    pub fn unmark(&mut self, path: &str) {
        self.reviewed.remove(path);
    }

    pub fn is_reviewed(&self, path: &str) -> bool {
        self.reviewed.contains(path)
    }
}
R
cat > crates/proofread/src/lib.rs <<'R'
pub mod coverage;
pub mod drafts;
pub mod state;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    pub findings: Vec<String>,
}
R
cat > crates/proofread/src/state.rs <<'R'
use std::path::PathBuf;

pub fn state_dir() -> PathBuf {
    dirs::state_dir().unwrap_or_default().join("proofread")
}
R
cat > README.md <<'R'
# Proofread

Drafts are kept per review in the state directory.
R
git add -A; git commit -qm "Keep drafts in one file per review"
git checkout -qb review-keyed-store
cat > crates/proofread-review/src/key.rs <<'R'
use sha2::{Digest, Sha256};

/// What names a review on this device: its source and its address.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReviewKey {
    source: String,
    address: String,
}

impl ReviewKey {
    pub fn new(source: impl Into<String>, address: impl Into<String>) -> Self {
        Self { source: source.into(), address: address.into() }
    }

    /// A stable file name for everything kept about this review.
    pub fn digest(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(self.source.as_bytes());
        hash.update([0]);
        hash.update(self.address.as_bytes());
        format!("{:x}", hash.finalize())
    }
}
R
cat > crates/proofread/src/review_store.rs <<'R'
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::key::ReviewKey;

#[derive(Clone, Copy)]
pub enum Kind {
    Draft,
    Coverage,
    Publications,
}

/// One directory per review, one file per kind.
pub struct ReviewStore {
    root: PathBuf,
}

impl ReviewStore {
    pub fn read(&self, key: &ReviewKey, kind: Kind) -> Option<Vec<u8>> {
        fs::read(self.path(key, kind)).ok()
    }

    pub fn write(&self, key: &ReviewKey, kind: Kind, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(key, kind);
        fs::create_dir_all(path.parent().unwrap())?;
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, bytes)?;
        fs::rename(&temporary, path)
    }

    fn path(&self, key: &ReviewKey, kind: Kind) -> PathBuf {
        let name = match kind {
            Kind::Draft => "draft.json",
            Kind::Coverage => "coverage.json",
            Kind::Publications => "publications.json",
        };
        self.root.join(key.digest()).join(name)
    }
}
R
python3 - <<'P'
import re
p='crates/proofread/src/drafts.rs'; s=open(p).read()
s=s.replace('''use std::fs;
use std::io;
use std::path::PathBuf;

use crate::key::ReviewKey;
use crate::Draft;

/// Where drafts live: one file per review, under the state directory.
pub struct DraftStore {
    dir: PathBuf,
}

impl DraftStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
''','''use std::io;

use crate::key::ReviewKey;
use crate::review_store::{Kind, ReviewStore};
use crate::Draft;

/// Drafts are one kind of file in the review-keyed store.
pub struct DraftStore {
    files: ReviewStore,
}

impl DraftStore {
    pub fn new(files: ReviewStore) -> Self {
        Self { files }
    }
''')
s=s.replace('''        let path = self.dir.join(format!("{}.json", key.digest()));
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(_) => Draft::default(),
        }''','''        self.files
            .read(key, Kind::Draft)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()''')
s=s.replace('''        let path = self.dir.join(format!("{}.json", key.digest()));
        write_atomic(&path, &serde_json::to_vec_pretty(draft)?)
    }
}

fn write_atomic(path: &PathBuf, bytes: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path)
}''','''        let bytes = serde_json::to_vec_pretty(draft)?;
        self.files.write(key, Kind::Draft, &bytes)
    }
}''')
open(p,'w').write(s)
p='crates/proofread/src/coverage.rs'; s=open(p).read()
s=s.replace('''    pub fn unmark(&mut self, path: &str) {
        self.reviewed.remove(path);
    }
''','''    /// Coverage is kept per review now, so a mark never leaks between two
    /// reviews of the same branch.
    pub fn unmark(&mut self, path: &str) -> bool {
        self.reviewed.remove(path)
    }
''')
open(p,'w').write(s)
p='crates/proofread/src/lib.rs'; s=open(p).read()
s=s.replace('pub mod drafts;\n','pub mod drafts;\npub mod review_store;\n')
open(p,'w').write(s)
open('README.md','a').write('\nEverything kept about a review (draft, coverage, publications) is in one\ndirectory named by the review key. Old state files are read in place.\n')
P
git add -A; git commit -qm "Keep one review-keyed file store for drafts, coverage and publications"
git checkout -q main
echo "$repo"
