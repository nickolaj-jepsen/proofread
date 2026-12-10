//! Which findings are about one file, for its row in the changed-file list.

use proofread_review::{FileId, Finding, FindingId};

/// How many of `findings` are about `file`.
pub fn count_in_file(findings: &[Finding], file: &FileId) -> usize {
    findings
        .iter()
        .filter(|finding| {
            finding
                .shown_file()
                .is_some_and(|context| context.file() == file)
        })
        .count()
}

/// The identities of the findings that are about `file`.
pub fn ids_in_file(findings: &[Finding], file: &FileId) -> Vec<FindingId> {
    findings
        .iter()
        .filter(|finding| {
            finding
                .shown_file()
                .is_some_and(|context| context.file() == file)
        })
        .map(|finding| finding.id().clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use proofread_review::{
        ComparisonContext, ComparisonId, FileContext, FindingTarget, SnapshotId,
    };

    use super::*;

    fn finding(id: &str, target: FindingTarget) -> Finding {
        let against = ComparisonContext::restore(
            ComparisonId::new("c"),
            SnapshotId::new("a"),
            SnapshotId::new("b"),
            "aaaaaaaaaa",
            "bbbbbbbbbb",
        );
        Finding::restore(FindingId::new(id), "Why?", against, target).expect("a finding")
    }

    fn on_file(path: &str) -> FindingTarget {
        FindingTarget::File(FileContext::new(FileId::new(path), path, None))
    }

    #[test]
    fn only_the_findings_about_a_file_are_counted_and_named_for_it() {
        let findings = [
            finding("one", on_file("src/lib.rs")),
            finding("other", on_file("src/main.rs")),
            finding("two", on_file("src/lib.rs")),
            finding("whole", FindingTarget::Comparison),
        ];
        let lib = FileId::new("src/lib.rs");
        assert_eq!(count_in_file(&findings, &lib), 2);
        assert_eq!(
            ids_in_file(&findings, &lib),
            [FindingId::new("one"), FindingId::new("two")]
        );
        assert_eq!(count_in_file(&findings, &FileId::new("README")), 0);
    }
}
