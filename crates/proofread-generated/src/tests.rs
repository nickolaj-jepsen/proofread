use super::*;
use crate::pattern::STEPS;

fn own(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

fn includes(lines: &[&str], path: &str) -> bool {
    Generated::with(&own(lines)).includes(path)
}

#[test]
fn the_known_names_are_generated_wherever_they_are() {
    for path in [
        "Cargo.lock",
        "tools/fuzz/Cargo.lock",
        "package-lock.json",
        "web/pnpm-lock.yaml",
        "flake.lock",
        "go.sum",
        "dist/app.min.js",
        "api/v1/service.pb.go",
        "node_modules/left-pad/index.js",
        "web/node_modules/left-pad/index.js",
        "vendor/github.com/pkg/errors/errors.go",
        "ios/Pods/Alamofire/Source.swift",
        "src/__generated__/Query.graphql.ts",
        "Forms/Main.Designer.cs",
        "crates/store/.sqlx/query-0a1b.json",
        "vendor/example.edu/tool/main.go",
        "ext/app/model.zep.c",
        "src/Excel_TLB.pas",
    ] {
        assert!(includes(&[], path), "{path}");
    }
    for path in [
        "src/lib.rs",
        "Cargo.toml",
        "cargo.lock.rs",
        "docs/Cargo.lock.md",
        "my-Cargo.lock",
        "vendor/mine/lib.go",
        ".sqlx/settings.json",
        "src/node_modules.rs",
        "",
    ] {
        assert!(!includes(&[], path), "{path}");
    }
}

#[test]
fn a_pattern_means_what_the_readme_says() {
    for (pattern, matched, not_matched) in [
        // A name, in any folder.
        (
            "schema.ts",
            &["schema.ts", "a/b/schema.ts"][..],
            &["schema.tsx", "a-schema.ts"][..],
        ),
        (
            "*.snap",
            &["a.snap", "t/b.snap", ".snap"],
            &["a.snap.txt", "snap"],
        ),
        (
            "v?.txt",
            &["v1.txt", "vé.txt"],
            &["v.txt", "v12.txt", "v/.txt"],
        ),
        // With a slash, from the top.
        ("/schema.ts", &["schema.ts"], &["a/schema.ts"]),
        (
            "docs/api",
            &["docs/api", "docs/api/a/b.md"],
            &["old/docs/api/a.md", "docs/apis"],
        ),
        ("docs/*.md", &["docs/a.md"], &["docs/a/b.md"]),
        // A folder, with all that is in it.
        (
            "dist/",
            &["dist/a.js", "web/dist/a/b.js"],
            &["dist", "web/dist"],
        ),
        ("dist", &["dist", "web/dist/a.js"], &["distant/a.js"]),
        // Any folders, also none.
        (
            "src/**/gen.rs",
            &["src/gen.rs", "src/a/b/gen.rs"],
            &["a/src/gen.rs"],
        ),
        (
            "**/gen/*.rs",
            &["gen/a.rs", "a/b/gen/c.rs"],
            &["gen/a/b.rs", "gen/a.ts"],
        ),
        ("gen/**", &["gen/a", "gen/a/b"], &["gen", "a/gen/b"]),
        (
            "a/**/b/**/c",
            &["a/b/c", "a/x/b/y/z/c", "a/b/b/c/d"],
            &["a/c/b", "b/c"],
        ),
        ("**", &["a", "a/b"], &[]),
        // Nothing else has a meaning.
        ("[id].tsx", &["app/[id].tsx"], &["app/i.tsx"]),
        (r"a\b", &[r"a\b"], &["ab", "a/b"]),
        ("Read.me", &["Read.me"], &["read.me", "Readxme"]),
        ("  spaced.txt ", &["spaced.txt"], &[" spaced.txt"]),
    ] {
        for path in matched {
            assert!(includes(&[pattern], path), "{pattern} matches {path}");
        }
        for path in not_matched {
            assert!(
                !includes(&[pattern], path),
                "{pattern} does not match {path}"
            );
        }
    }
}

#[test]
fn the_last_line_that_matches_decides() {
    assert!(!includes(&["!Cargo.lock"], "Cargo.lock"));
    assert!(includes(&["!/Cargo.lock"], "fuzz/Cargo.lock"));
    assert!(!includes(&["!*.lock"], "fuzz/flake.lock"));
    assert!(includes(&["!*.lock", "flake.lock"], "flake.lock"));
    assert!(!includes(&["flake.lock", "! *.lock"], "flake.lock"));
    // As Git would not: an exception counts in a folder that is taken in too.
    assert!(!includes(&["dist/", "!dist/keep.js"], "dist/keep.js"));
    assert!(includes(&["dist/", "!dist/keep.js"], "dist/other.js"));
}

#[test]
fn notes_and_empty_lines_say_nothing() {
    let lines = own(&["# *", "", "  ", "dist/", "  # !dist/"]);
    assert_eq!(check(&lines), Ok(()));
    assert_eq!(patterns(&lines), 1);
    assert!(Generated::with(&lines).includes("dist/a"));
    assert!(!Generated::with(&lines).includes("src/a"));
}

#[test]
fn a_line_that_cannot_be_used_is_told_by_its_number_and_spoils_no_other() {
    let long = "é".repeat(257);
    for (line, said) in [
        ("!", "Line 3 names no file."),
        ("/", "Line 3 names no file."),
        ("!//", "Line 3 has two / in a row."),
        ("a//b", "Line 3 has two / in a row."),
        ("//a", "Line 3 has two / in a row."),
        (
            "../a",
            "Line 3 goes through . or .., and no file's path does.",
        ),
        (
            "./a",
            "Line 3 goes through . or .., and no file's path does.",
        ),
        ("a\u{7}b", "Line 3 holds a character that cannot be seen."),
        (long.as_str(), "Line 3 is longer than 256 characters."),
    ] {
        let lines = own(&["# mine", "dist/", line, "gen/"]);
        let refused = check(&lines).expect_err(line);
        assert_eq!(refused.to_string(), said);
        let generated = Generated::with(&lines);
        assert!(generated.includes("dist/a") && generated.includes("gen/a"));
        assert!(!generated.includes("src/a"));
    }
    assert_eq!(check(&own(&["é".repeat(256).as_str()])), Ok(()));
}

#[test]
fn too_many_lines_are_refused_and_the_first_ones_count() {
    let mut lines = vec!["no-such".to_owned(); MAX_LINES - 1];
    lines.push("dist/".to_owned());
    assert_eq!(check(&lines), Ok(()));
    lines.push("gen/".to_owned());
    let refused = check(&lines).expect_err("one too many");
    assert_eq!(refused.to_string(), "There are more than 500 lines.");
    let generated = Generated::with(&lines);
    assert!(generated.includes("dist/a") && !generated.includes("gen/a"));
}

/// How often a character of the pattern was held against one of the path.
fn steps(pattern: &str, path: &str) -> usize {
    let pattern = Pattern::parse(pattern).expect("a pattern");
    let names: Vec<&str> = path.split('/').collect();
    STEPS.with(|steps| steps.set(0));
    pattern.matches(&names);
    STEPS.with(std::cell::Cell::get)
}

#[test]
fn a_hostile_path_costs_time_in_proportion_to_its_length() {
    let many_stars = format!("{}b", "*a".repeat(120));
    let late_miss = format!("*{}b", "a".repeat(200));
    let folders = format!("{}b", "a*/**/".repeat(40));
    let a_run = format!("**/{}b", "a/".repeat(100));
    for pattern in [&many_stars, &late_miss, &folders, &a_run] {
        for unit in ["a", "a/", "aaaa/"] {
            let cost = |times: usize| steps(pattern, &unit.repeat(times));
            let (one, two) = (cost(2_000), cost(4_000));
            assert!(
                two <= one * 2 + one / 2 + 100,
                "{pattern} on {unit}: {one} steps, {two} for twice the path"
            );
            let most = (pattern.len() + 1) * (unit.len() * 4_000 + 1);
            assert!(two <= most * 2, "{pattern} on {unit}: {two} steps");
        }
    }
}

#[test]
fn any_text_is_a_path() {
    for path in [
        "/",
        "//",
        "a//b",
        "\u{202e}txt.lock",
        "é/ü\u{0}",
        "a/../Cargo.lock",
    ] {
        Generated::with(&own(&["*", "**/a/**", "?/?"])).includes(path);
    }
    assert!(includes(&[], "a/../Cargo.lock"));
}

#[test]
fn a_pattern_of_its_own_knows_none_of_the_built_in_names() {
    let pattern = PathPattern::parse("src/**").expect("a pattern");
    assert!(pattern.matches("src/reader.rs"));
    assert!(pattern.matches("src/view/detail.rs"));
    assert!(!pattern.matches("Cargo.lock"));
    assert!(!pattern.matches("docs/src.md"));
    assert_eq!(PathPattern::parse("a//b"), Err(Unusable::TwoSlashes));
}
