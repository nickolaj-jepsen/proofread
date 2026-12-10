//! How a branch comparison turns two revisions into one original/modified pair.

/// How a target and a feature revision become one original/modified pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum BranchComparisonMode {
    /// The feature tip against the point where it left the target.
    ///
    /// This is the default: work that landed on the target after the feature
    /// began is not presented as something the feature proposes.
    MergeBase,
    /// The feature tip against the target tip, as the two trees stand.
    ///
    /// Anything the target gained since the feature left it appears as a
    /// reversal, which is exactly what makes this mode honest about divergence.
    TipToTip,
}

impl BranchComparisonMode {
    /// The mode's name for a reader.
    pub fn label(self) -> &'static str {
        match self {
            Self::MergeBase => "Merge base",
            Self::TipToTip => "Tip to tip",
        }
    }

    /// A stable token naming the mode inside identities.
    pub fn token(self) -> &'static str {
        match self {
            Self::MergeBase => "merge-base",
            Self::TipToTip => "tip-to-tip",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BranchComparisonMode;

    #[test]
    fn the_tokens_and_labels_saved_data_holds_never_change() {
        assert_eq!(BranchComparisonMode::MergeBase.token(), "merge-base");
        assert_eq!(BranchComparisonMode::TipToTip.token(), "tip-to-tip");
        assert_eq!(BranchComparisonMode::MergeBase.label(), "Merge base");
        assert_eq!(BranchComparisonMode::TipToTip.label(), "Tip to tip");
    }
}
