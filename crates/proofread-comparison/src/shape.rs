#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ReviewPreset {
    Commit,
    ToTip,
    UpToHere,
    Branch,
    Since,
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

    pub fn from_token(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.token() == token)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ReviewShape {
    pub preset: ReviewPreset,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewFacts {
    pub subject: Option<String>,
    pub author: Option<String>,
    pub newest_seconds: Option<i64>,
    pub oldest_seconds: Option<i64>,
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
