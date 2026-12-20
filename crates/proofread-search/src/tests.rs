// A range here is where a term was found, never numbers to list.
#![allow(clippy::single_range_in_vec_init)]

use super::*;

/// 2026-12-20 12:00 UTC, read two hours east of it.
const NOON: i64 = 1_797_768_000;
const NOW: Now = Now::new(NOON, 7200);
const DAY: i64 = 86_400;

const ID: &str = "18d2f4a7be0c51d3a9e6f20b4c7d8e9f01a2b3c4";

fn commit() -> Commit<'static> {
    Commit::new(
        ID,
        "Read a missing file as empty text",
        "A file deleted in the change has no text on one side.\nThe reader used to panic on it.",
        "Mira K",
        NOON - 9 * DAY,
    )
}

fn finds(query: &str) -> bool {
    Query::parse(query).matches(&commit(), NOW).is_some()
}

fn read(query: &str) -> Vec<(String, String, bool)> {
    let query = Query::parse(query);
    let terms = query.terms().iter();
    terms
        .map(|term| {
            (
                term.label().to_owned(),
                term.value().to_owned(),
                term.is_negated(),
            )
        })
        .collect()
}

fn term(label: &str, value: &str) -> (String, String, bool) {
    (label.to_owned(), value.to_owned(), false)
}

fn not(label: &str, value: &str) -> (String, String, bool) {
    (label.to_owned(), value.to_owned(), true)
}

fn problem(query: &str) -> Option<Problem> {
    let query = Query::parse(query);
    assert_eq!(query.terms().len(), 1, "{query:?}");
    query.terms()[0].problem().cloned()
}

#[test]
fn a_query_is_read_into_words_phrases_patterns_and_qualifiers() {
    assert_eq!(
        read(
            r#"cache "empty text" /read(er)?/ content:unwrap added:"fn read" removed:/a b/ is:merge"#
        ),
        [
            term("text", "cache"),
            term("phrase", "empty text"),
            term("pattern", "/read(er)?/"),
            term("content", "unwrap"),
            term("added", "fn read"),
            term("removed", "/a b/"),
            term("is", "merge"),
        ]
    );
    assert_eq!(
        read(r#"-wip -"two words" -/x+/ -author:mira -content:todo"#),
        [
            not("text", "wip"),
            not("phrase", "two words"),
            not("pattern", "/x+/"),
            not("author", "mira"),
            not("content", "todo"),
        ]
    );
    assert_eq!(read("  "), []);
    assert_eq!(
        read(r#""" a"#),
        [term("text", "a")],
        "an empty phrase is no term"
    );
    assert_eq!(read("-"), [term("text", "-")], "a dash alone is a word");
    assert_eq!(
        read(r#""not closed  "#),
        [term("phrase", "not closed")],
        "a phrase being typed runs to the end"
    );
}

#[test]
fn a_term_knows_its_bytes_in_the_text() {
    let query = Query::parse("  añb  -path:src/** ");
    let spans: Vec<_> = query.terms().iter().map(Term::span).collect();
    assert_eq!(spans, [2..6, 8..20]);
    assert_eq!(&"  añb  -path:src/** "[8..20], "-path:src/**");
}

#[test]
fn a_word_before_a_colon_that_is_no_qualifier_is_text() {
    assert_eq!(read("std::fs"), [term("text", "std::fs")]);
    assert_eq!(read("in:added"), [term("text", "in:added")]);
    assert_eq!(read("Is:merge"), [term("text", "Is:merge")]);
    assert_eq!(
        read("src/reader.rs"),
        [term("text", "src/reader.rs")],
        "a slash inside a word starts no pattern"
    );
}

#[test]
fn a_term_that_cannot_be_asked_says_why() {
    assert_eq!(problem("is:"), Some(Problem::NoValue));
    assert_eq!(problem(r#"content:"""#), Some(Problem::NoValue));
    assert_eq!(
        problem("is:merged"),
        Some(Problem::NotKnown { takes: &STATES })
    );
    assert_eq!(
        problem("is:merged").expect("a problem").to_string(),
        "takes merge, reviewed, unreviewed"
    );
    assert_eq!(problem("after:soon"), Some(Problem::NotADay));
    assert_eq!(problem("before:2026-02-30"), Some(Problem::NotADay));
    assert_eq!(problem("after:-3d"), Some(Problem::NotADay));
    assert_eq!(problem("/unwrap"), Some(Problem::OpenPattern));
    assert_eq!(problem("/etc/passwd"), Some(Problem::OpenPattern));
    assert_eq!(problem("added:/unwrap"), Some(Problem::OpenPattern));
    assert_eq!(
        problem("/a(/"),
        Some(Problem::NotAPattern("unclosed group".to_owned()))
    );
    assert_eq!(problem("path:!src"), Some(Problem::Exception));
    assert_eq!(
        problem("path:a//b"),
        Some(Problem::Path(Unusable::TwoSlashes))
    );
    assert_eq!(problem(&"x".repeat(MAX_TERM)), None);
    assert_eq!(problem(&"x".repeat(MAX_TERM + 1)), Some(Problem::TooLong));
    assert_eq!(problem("/"), None, "a slash alone is a word");
    assert_eq!(problem("author:mira"), None);
}

#[test]
fn a_query_of_nothing_usable_is_empty_and_matches_every_commit() {
    assert!(Query::parse("").is_empty());
    assert!(Query::parse("is:merged /a(/").is_empty());
    assert!(!Query::parse("is:merged cache").is_empty());
    assert!(finds(""));
    assert!(finds("is:merged"));
}

#[test]
fn every_word_must_be_in_the_subject_or_the_description() {
    assert!(finds("missing"));
    assert!(finds("missing panic"), "one in the subject, one below it");
    assert!(!finds("missing cache"));
    assert!(finds(r#""empty text""#));
    assert!(!finds(r#""text empty""#));
    assert!(finds("/pani[ck]+/"));
    assert!(finds("missing -cache"));
    assert!(!finds("missing -panic"));
    assert!(!finds("-missing"));
}

#[test]
fn lower_case_finds_any_case_and_a_capital_only_its_own() {
    assert!(finds("read"));
    assert!(finds("Read"));
    assert!(!finds("READ"));
    assert!(finds("the reader"), "The reader, in the description");
    assert!(!finds("/the Reader/"));
    assert!(finds(r"/\Sead/"), "an escape's capital asks for no case");
}

#[test]
fn what_is_found_is_given_back_in_order_and_made_one_where_it_overlaps() {
    let found = Query::parse("file fil text")
        .matches(&commit(), NOW)
        .expect("a match");
    assert_eq!(found.subject(), [15..19, 29..33]);
    assert_eq!(found.body(), [2..6, 36..40]);
    assert!(found.id().is_empty());
    let found = Query::parse("is:unreviewed")
        .matches(&commit(), NOW)
        .expect("a match");
    assert_eq!(found, Found::default());
}

#[test]
fn four_hex_digits_or_more_also_find_a_commit_by_the_start_of_its_id() {
    assert_eq!(read("18d2"), [term("text or id", "18d2")]);
    assert_eq!(read("18d"), [term("text", "18d")]);
    assert_eq!(read("18D2"), [term("text", "18D2")]);
    let found = Query::parse("18d2f4a")
        .matches(&commit(), NOW)
        .expect("a match");
    assert_eq!(found.id(), [0..7]);
    assert!(!finds("8d2f"), "only its start");
    let facade = Commit::new(ID, "Add a facade", "", "", 0);
    let found = Query::parse("facade")
        .matches(&facade, NOW)
        .expect("a match");
    assert_eq!(
        found.subject(),
        [6..12],
        "a hex word is still looked for as text"
    );
    assert!(found.id().is_empty());
    assert!(!finds("deed"));
    assert!(finds("-18d2"), "a commit is not left out by its id");
}

#[test]
fn author_takes_a_part_of_the_name_in_any_case_and_one_of_several() {
    assert!(finds("author:mira"));
    assert!(finds("author:MIRA"));
    assert!(finds(r#"author:"ra k""#));
    assert!(!finds("author:hedy"));
    assert!(finds("author:hedy author:mira"));
    assert!(!finds("author:mira -author:mira"));
    assert!(finds("-author:hedy"));
}

#[test]
fn is_tells_merges_and_reviewed_commits() {
    assert!(!finds("is:merge"));
    assert!(finds("-is:merge"));
    assert!(finds("is:unreviewed"));
    assert!(!finds("is:reviewed"));
    assert!(Query::parse("-is:reviewed").has_reviewed());
    assert!(Query::parse("is:unreviewed").has_reviewed());
    assert!(!Query::parse("is:merge reviewed").has_reviewed());
    let query = Query::parse("is:merge is:reviewed");
    let merge = commit().merge(true);
    assert!(query.matches(&merge, NOW).is_none());
    assert!(query.matches(&merge.reviewed(true), NOW).is_some());
}

#[test]
fn an_age_counts_back_from_now_and_a_day_starts_at_the_reviewers_midnight() {
    assert!(finds("after:9d"));
    assert!(!finds("after:8d"));
    assert!(finds("before:8d"));
    assert!(!finds("before:9d"));
    assert!(finds("after:2w"));
    assert!(!finds("after:1w"));
    assert!(finds("-after:1w"));
    // The commit is from 2026-12-11 14:00 where the reviewer is.
    assert!(finds("after:2026-12-11"));
    assert!(!finds("after:2026-12-12"));
    assert!(finds("before:2026-12-12"));
    assert!(!finds("before:2026-12-11"));
    let late = Commit::new(ID, "", "", "", NOON - 9 * DAY + 10 * 3600);
    let query = Query::parse("after:2026-12-12");
    assert!(
        query.matches(&late, NOW).is_some(),
        "22:00 UTC on the 11th is the 12th two hours east"
    );
    assert!(query.matches(&late, Now::new(NOON, 0)).is_none());
}

#[test]
fn a_day_is_a_real_day_of_the_calendar() {
    for day in ["2024-02-29", "2026-12-31", "1970-01-01", "0d", "52w"] {
        assert!(Day::parse(day).is_some(), "{day}");
    }
    for day in [
        "2026-02-29",
        "2026-13-01",
        "2026-00-10",
        "2026-1-1",
        "26-12-10",
        "2026-12-10-1",
        "d",
        "3",
        "3m",
        "+3d",
        "9999999999d",
        " 3d",
    ] {
        assert!(Day::parse(day).is_none(), "{day}");
    }
    assert_eq!(Day::parse("1970-01-01"), Some(Day::Dated { day: 0 }));
    assert_eq!(
        Day::parse("2026-12-20"),
        Some(Day::Dated { day: NOON / DAY })
    );
    assert_eq!(Day::parse("2w"), Some(Day::Ago { days: 14 }));
}

#[test]
fn on_is_handed_to_whoever_reads_the_repository() {
    let query = Query::parse("on:follow-renames -on:main on:v0.3.1 cache");
    assert_eq!(query.on(), ["follow-renames", "v0.3.1"]);
    assert_eq!(query.not_on(), ["main"]);
    assert!(Query::parse("cache").on().is_empty());
}

#[test]
fn a_file_counts_by_one_of_the_paths_and_none_of_the_left_out() {
    let query = Query::parse("path:src/** path:*.md -path:src/generated");
    assert!(query.has_paths());
    assert!(query.accepts_path("src/reader.rs"));
    assert!(query.accepts_path("docs/reader.md"));
    assert!(!query.accepts_path("Cargo.toml"));
    assert!(!query.accepts_path("src/generated/api.rs"));
    let query = Query::parse("-path:tests");
    assert!(query.accepts_path("src/reader.rs"));
    assert!(!query.accepts_path("tests/reader.rs"));
    let query = Query::parse("cache");
    assert!(!query.has_paths());
    assert!(query.accepts_path("anything"));
}

#[test]
fn content_is_looked_for_in_the_lines_a_commit_adds_and_removes() {
    let removed = r#"    std::fs::read_to_string(path).expect("the file exists")"#;
    let added = "    std::fs::read_to_string(path).unwrap_or_default()";
    let look = |query: &str| {
        let query = Query::parse(query);
        assert!(query.has_content(), "{query:?}");
        let mut content = query.content();
        let ranges = (
            content.line(Side::Removed, removed),
            content.line(Side::Added, added),
        );
        (content.is_found(), ranges)
    };
    assert_eq!(
        look("content:read_to_string"),
        (true, (vec![13..27], vec![13..27]))
    );
    assert_eq!(
        look("added:unwrap_or_default"),
        (true, (vec![], vec![34..51]))
    );
    assert_eq!(look("removed:unwrap_or_default"), (false, (vec![], vec![])));
    assert_eq!(look("removed:expect"), (true, (vec![34..40], vec![])));
    assert_eq!(
        look("removed:expect added:unwrap"),
        (true, (vec![34..40], vec![34..40])),
        "each term in some line, and not both in one"
    );
    assert!(!look("content:expect content:digest").0);
    assert!(look("content:expect -content:digest").0);
    assert!(!look("content:read -added:unwrap").0);
    assert!(look("content:read -removed:unwrap").0);
    assert!(look(r#"content:"the file""#).0);
    assert!(!look(r"content:/unwrap_or(_else)?\(/").0);
    assert!(look(r"content:/unwrap_or(_default)?\(/").0);
    assert!(
        !look("content:Read_to_string").0,
        "a capital asks for its case"
    );
    assert!(!Query::parse("cache path:src").has_content());
}

#[test]
fn a_fresh_look_forgets_the_commit_before() {
    let query = Query::parse("added:digest");
    let mut first = query.content();
    first.line(Side::Added, "fn digest(path: &str) -> String {");
    assert!(first.is_found());
    assert!(!query.content().is_found());
    assert!(Query::parse("-added:digest").content().is_found());
}
