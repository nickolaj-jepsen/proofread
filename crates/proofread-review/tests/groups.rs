//! Review groups are ordered metadata over explicit comparison references.
//!
//! These tests pin the review model's own invariants: identity is stable, a
//! reference resolves only against the exact snapshot pair and files it names,
//! and groups may overlap while keeping provider order.

use proofread_review::{
    ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, GroupId, GroupReference,
    REVIEW_GROUP_CONTRACT_VERSION, ReviewGroup, ReviewGroups, Snapshot, SnapshotId,
};

fn present(path: &str, text: &str) -> FileSide {
    FileSide::present(path, Content::text(text))
}

fn comparison(short: &str, files: &[&str]) -> Comparison {
    Comparison::new(
        ComparisonId::new(format!("sample/commit/{short}")),
        Snapshot::new(
            SnapshotId::new(format!("sample/commit/{short}/parent")),
            "Parent",
        ),
        Snapshot::new(SnapshotId::new(format!("sample/commit/{short}")), short),
        files.iter().map(|path| {
            ChangedFile::new(
                FileId::new(*path),
                present(path, "before\n"),
                present(path, "after\n"),
            )
        }),
    )
}

fn reference(comparison: &Comparison, files: &[&str]) -> GroupReference {
    GroupReference::new(
        comparison.id().clone(),
        comparison.original().id().clone(),
        comparison.modified().id().clone(),
        files.iter().map(|path| FileId::new(*path)),
    )
}

#[test]
fn a_reference_resolves_only_against_its_exact_snapshot_pair_and_files() {
    let compared = comparison("4f2a1c9", &["Cargo.toml", "src/lib.rs"]);
    let selected = reference(&compared, &["src/lib.rs"]);

    assert!(selected.resolves_against(&compared));
    assert_eq!(
        selected.first_file().map(FileId::as_str),
        Some("src/lib.rs")
    );

    // The same comparison identity paired with other snapshots is a different
    // original/modified pair and must not silently accept the reference.
    let other = Comparison::new(
        compared.id().clone(),
        Snapshot::new(
            SnapshotId::new("sample/commit/other/parent"),
            "Other parent",
        ),
        Snapshot::new(SnapshotId::new("sample/commit/other"), "other"),
        compared.files().to_vec(),
    );
    assert!(!selected.resolves_against(&other));

    // A file that is not part of the comparison does not resolve either.
    let missing_file = reference(&compared, &["src/missing.rs"]);
    assert!(!missing_file.resolves_against(&compared));

    // A reference naming a whole comparison carries no selected file.
    let whole = reference(&compared, &[]);
    assert!(whole.resolves_against(&compared));
    assert_eq!(whole.first_file(), None);
}

#[test]
fn groups_keep_provider_order_identity_and_destination() {
    let first = comparison("4f2a1c9", &["Cargo.toml", "src/lib.rs"]);
    let second = comparison("6f1a2b3", &["fixtures/review.record"]);

    let groups = ReviewGroups::new([
        ReviewGroup::new(
            GroupId::new("composition"),
            "Application composition",
            [reference(&first, &["src/lib.rs"])],
        )
        .with_explanation("The window and its entry point arrive together."),
        ReviewGroup::new(
            GroupId::new("record"),
            "Review record",
            [reference(&second, &["fixtures/review.record"])],
        ),
    ]);

    assert_eq!(REVIEW_GROUP_CONTRACT_VERSION, 1);
    assert_eq!(groups.len(), 2);
    let ordered: Vec<_> = groups.groups().iter().map(ReviewGroup::id).collect();
    assert_eq!(
        ordered,
        [&GroupId::new("composition"), &GroupId::new("record")],
        "provider order is preserved, not sorted or regrouped"
    );
    let composition = groups
        .group(&GroupId::new("composition"))
        .expect("a group is found by its stable identity");
    assert_eq!(composition.title(), "Application composition");
    assert_eq!(
        composition.explanation(),
        Some("The window and its entry point arrive together.")
    );
    assert_eq!(composition.references().len(), 1);
    assert!(
        groups.group(&GroupId::new("unknown")).is_none(),
        "a group that was not provided is not invented"
    );
}

#[test]
fn groups_may_overlap_in_one_comparison_and_refer_to_different_snapshot_pairs() {
    let shared = comparison("9b3e0d7", &["src/lib.rs", "src/view.rs"]);
    let record = comparison("8b3c4d5", &["fixtures/review.record"]);

    let groups = ReviewGroups::new([
        ReviewGroup::new(
            GroupId::new("composition"),
            "Application composition",
            [reference(&shared, &["src/lib.rs"])],
        ),
        ReviewGroup::new(
            GroupId::new("layout"),
            "Workspace layout",
            [reference(&shared, &["src/view.rs"])],
        ),
        ReviewGroup::new(
            GroupId::new("record"),
            "Review record",
            [reference(&record, &["fixtures/review.record"])],
        ),
    ]);

    let composition = groups.group(&GroupId::new("composition")).unwrap();
    let layout = groups.group(&GroupId::new("layout")).unwrap();
    assert_eq!(
        composition.references()[0].comparison(),
        layout.references()[0].comparison(),
        "two groups reference the same comparison"
    );
    assert_ne!(
        composition.references()[0].first_file(),
        layout.references()[0].first_file(),
        "and they overlap on different selected files"
    );
    let record_reference = &groups.group(&GroupId::new("record")).unwrap().references()[0];
    assert_ne!(
        record_reference.original(),
        composition.references()[0].original(),
        "a group may refer to its own original/modified snapshot pair"
    );
    assert!(record_reference.resolves_against(&record));
}

#[test]
fn every_selected_comparison_and_file_is_an_ordered_member() {
    let first = comparison("9b3e0d7", &["src/lib.rs", "src/view.rs", "docs/layout.md"]);
    let second = comparison("c81f7b2", &["src/view.rs", "docs/layout.md"]);
    let whole = comparison("e57d10a", &["src/view.rs"]);
    let group = ReviewGroup::new(
        GroupId::new("layout"),
        "Workspace layout",
        [
            reference(&first, &["src/view.rs", "docs/layout.md"]),
            reference(&second, &["src/view.rs"]),
            // A reference with no file selects the comparison itself, so it is
            // still one reachable destination.
            reference(&whole, &[]),
        ],
    );

    let members: Vec<_> = group
        .members()
        .map(|member| (member.comparison().clone(), member.file().cloned()))
        .collect();
    assert_eq!(
        members,
        vec![
            (first.id().clone(), Some(FileId::new("src/view.rs"))),
            (first.id().clone(), Some(FileId::new("docs/layout.md"))),
            (second.id().clone(), Some(FileId::new("src/view.rs"))),
            (whole.id().clone(), None),
        ],
        "provider order is preserved across references and their files"
    );
    assert_eq!(group.member_count(), 4);
    assert!(group.member(4).is_none(), "there is no fifth destination");

    let layout_note = group.member(1).expect("the second destination");
    assert_eq!(layout_note.modified(), first.modified().id());
    assert!(layout_note.resolves_against(&first));
    assert!(
        !layout_note.resolves_against(&second),
        "a member resolves only against its own snapshot pair"
    );
    let comparison_only = group.member(3).expect("the comparison destination");
    assert_eq!(comparison_only.file(), None);
    assert!(comparison_only.resolves_against(&whole));
}
