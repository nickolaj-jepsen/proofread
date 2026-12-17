use proofread_review::ComparisonTools;
use proofread_text_diff::TextComparisonTool;

pub fn comparison_tools() -> ComparisonTools {
    ComparisonTools::new().with(TextComparisonTool::new())
}
