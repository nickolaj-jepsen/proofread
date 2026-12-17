#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum BranchComparisonMode {
    MergeBase,
    TipToTip,
}

impl BranchComparisonMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::MergeBase => "Merge base",
            Self::TipToTip => "Tip to tip",
        }
    }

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
