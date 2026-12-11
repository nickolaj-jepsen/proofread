//! What a branch review was started as, and what its commits are.
//!
//! A branch review is two pinned revisions and a mode. Which preset chose them
//! ("this commit alone", "a range") cannot be read back from the revisions, and
//! the review is named by it, so it is kept beside them: an attribute of the
//! review, never part of what the review is.

/// The preset a branch review was started from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ReviewPreset {
    /// One commit: its first parent to the commit.
    Commit,
    /// A commit's first parent to the tip of a branch.
    ToTip,
    /// The merge base of a branch and the default branch, up to a commit.
    UpToHere,
    /// A whole branch into another: the review the picker starts.
    Branch,
    /// What a branch gained since the head of an earlier review.
    Since,
    /// A range of commits, from the parent of the oldest to the newest.
    Range,
}

impl ReviewPreset {
    const ALL: [Self; 6] = [
        Self::Commit,
        Self::ToTip,
        Self::UpToHere,
        Self::Branch,
        Self::Since,
        Self::Range,
    ];

    /// A stable token naming the preset in saved data and in test ids.
    pub fn token(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::ToTip => "to-tip",
            Self::UpToHere => "up-to-here",
            Self::Branch => "branch",
            Self::Since => "since",
            Self::Range => "range",
        }
    }

    /// The preset a token names.
    pub fn from_token(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.token() == token)
    }
}

/// How a branch review was started: the preset, and what the revisions do not
/// say.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ReviewShape {
    pub preset: ReviewPreset,
    /// For a range, the full id of its oldest commit: the base is that
    /// commit's parent.
    pub oldest: Option<String>,
    /// For a review since an earlier one, the date of that review, as the
    /// reviewer reads it ("9 Dec").
    pub reviewed_on: Option<String>,
}

impl ReviewShape {
    #[must_use]
    pub fn new(preset: ReviewPreset) -> Self {
        Self {
            preset,
            oldest: None,
            reviewed_on: None,
        }
    }
}

/// What the commits of a review are, taken when they were read, for the line
/// that says more than the review's name. A fact that is not known is absent:
/// a list that was cut short knows no count, no oldest time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewFacts {
    /// The newest commit's subject and author, and when it was authored, in
    /// seconds since the Unix epoch.
    pub subject: Option<String>,
    pub author: Option<String>,
    pub newest_seconds: Option<i64>,
    /// When the oldest commit was authored.
    pub oldest_seconds: Option<i64>,
    /// How many commits the review holds, and how many authors wrote them.
    pub count: Option<usize>,
    pub authors: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::ReviewPreset;

    #[test]
    fn the_tokens_saved_data_and_test_ids_hold_never_change() {
        let tokens = [
            (ReviewPreset::Commit, "commit"),
            (ReviewPreset::ToTip, "to-tip"),
            (ReviewPreset::UpToHere, "up-to-here"),
            (ReviewPreset::Branch, "branch"),
            (ReviewPreset::Since, "since"),
            (ReviewPreset::Range, "range"),
        ];
        for (preset, token) in tokens {
            assert_eq!(preset.token(), token);
            assert_eq!(ReviewPreset::from_token(token), Some(preset));
        }
        assert_eq!(ReviewPreset::from_token("pull"), None);
    }
}
