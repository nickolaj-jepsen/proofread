//! The comparison tools this build registers, highest priority first.
//!
//! Built-in tools are registered through the same
//! [`proofread_review::ComparisonTools`] contract an optional tool will use, so
//! the workspace selects a tool instead of branching per tool.

use proofread_review::ComparisonTools;
use proofread_text_diff::TextComparisonTool;

/// The tools the production workspace selects comparisons through.
pub fn comparison_tools() -> ComparisonTools {
    ComparisonTools::new().with(TextComparisonTool::new())
}
