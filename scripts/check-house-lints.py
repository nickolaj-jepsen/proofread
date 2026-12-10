#!/usr/bin/env python3
"""Reject interface code that breaks a house rule.

The rules live in `scripts/house-lints.toml` (one table per rule). They run
over the interface sources: the `src` of every crate in `ROOTS` in
`crates/proofread/src/ui_sources.rs`, which this script reads instead of
copying, so the two cannot drift. Strings and comments are told apart by a
small Rust lexer (line and nested block comments, strings, raw strings, byte
strings, character literals), so a rule over string literals never reads code
and a rule over code never reads a comment or a string.

A string that is an identifier (lowercase letters, digits and `_.:/{}?-`, with at
least one of `-_.:/` inside, such as an element id or a command id) is not
interface text; a rule with `skip_identifiers = true` leaves it out. A single
lowercase word such as "discussion" may be a label, so it is text.

Waiver: a rule with `waivable = true` passes a hit when a comment on the same
line reads `// house-lint: allow <rule> <reason>`; the reason is required.

(`--self-test` checks this script itself; `just check` runs both.)
"""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RULES_FILE = ROOT / "scripts" / "house-lints.toml"
UI_SOURCES = ROOT / "crates" / "proofread" / "src" / "ui_sources.rs"
GLOSSARY = ROOT / "GLOSSARY.md"
WAIVER = re.compile(r"//\s*house-lint:\s*allow\s+([\w-]+)\s+\S")


class LintError(Exception):
    pass


def lex(text: str) -> tuple[str, str, str]:
    """Split Rust source into (code, strings, comments), each as long as the
    source with every other part blanked to spaces (newlines kept), so a
    position and a line number mean the same in all three."""
    code, strings, comments = [], [], []

    def put(kind: str, chunk: str) -> None:
        for target, name in ((code, "c"), (strings, "s"), (comments, "m")):
            target.append(
                chunk if name == kind else re.sub(r"[^\n]", " ", chunk)
            )

    i, n = 0, len(text)
    while i < n:
        two = text[i : i + 2]
        if two == "//":
            j = text.find("\n", i)
            j = n if j < 0 else j
            put("m", text[i:j])
            i = j
        elif two == "/*":
            depth, j = 1, i + 2
            while j < n and depth:
                if text[j : j + 2] == "/*":
                    depth, j = depth + 1, j + 2
                elif text[j : j + 2] == "*/":
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            put("m", text[i:j])
            i = j
        else:
            raw = re.compile(r'(?:b|c)?r(#*)"').match(text, i)
            if raw and (i == 0 or not re.match(r"\w", text[i - 1])):
                end = text.find('"' + raw.group(1), raw.end())
                j = n if end < 0 else end + 1 + len(raw.group(1))
                put("s", text[i:j])
                i = j
            elif text[i] == '"' or (
                text[i] in "bc"
                and text[i + 1 : i + 2] == '"'
                and (i == 0 or not re.match(r"\w", text[i - 1]))
            ):
                j = i + (1 if text[i] == '"' else 2)
                while j < n and text[j] != '"':
                    j += 2 if text[j] == "\\" else 1
                j = min(j + 1, n)
                put("s", text[i:j])
                i = j
            elif text[i] == "'":
                char = re.compile(r"'(?:\\(?:u\{[0-9a-fA-F_]+\}|x..|.)|[^\\'\n])'").match(
                    text, i
                )
                if char:
                    put("c", text[i : char.end()])
                    i = char.end()
                else:
                    put("c", "'")
                    i += 1
            else:
                put("c", text[i])
                i += 1
    return "".join(code), "".join(strings), "".join(comments)


def ui_roots() -> list[str]:
    text = UI_SOURCES.read_text()
    match = re.search(r"const ROOTS:\s*\[&str;\s*\d+\]\s*=\s*\[(.*?)\];", text, re.S)
    if not match:
        raise LintError(f"no `ROOTS` list in {UI_SOURCES.relative_to(ROOT)}")
    code = lex(match.group(1))[1]
    roots = re.findall(r'"([^"]+)"', code)
    if not roots:
        raise LintError("`ROOTS` in ui_sources.rs holds no crate")
    return roots


def glossary_avoid(text: str) -> list[str]:
    words: list[str] = []
    for line in text.splitlines():
        match = re.match(r"_Avoid_:\s*(.+)$", line.strip())
        if match:
            words += [w.strip() for w in match.group(1).split(",") if w.strip()]
    return words


def load_rules(text: str, avoid: list[str]) -> list[dict]:
    rules = []
    for name, rule in tomllib.loads(text).get("rule", {}).items():
        if not rule.get("enabled", True):
            continue
        kind = rule.get("kind")
        if kind == "glossary-avoid":
            if not avoid:
                raise LintError(f"rule {name}: GLOSSARY.md marks no _Avoid_ word")
            pattern = r"\b(?:" + "|".join(re.escape(w) for w in avoid) + r")\b"
            where = "strings"
        elif kind in ("string", "code"):
            pattern = rule["pattern"]
            where = "strings" if kind == "string" else "code"
        else:
            raise LintError(f"rule {name}: unknown kind {kind!r}")
        rules.append(
            {
                "name": name,
                "regex": re.compile(pattern, re.I if where == "strings" else 0),
                "where": where,
                "waivable": bool(rule.get("waivable", False)),
                "skip_ids": bool(rule.get("skip_identifiers", False)),
                "message": rule.get("message", ""),
            }
        )
    return rules


def check_source(path: str, text: str, rules: list[dict]) -> list[str]:
    code, strings, comments = lex(text)
    layers = {"code": code, "strings": strings}
    no_ids = re.sub(
        r'"[a-z0-9_.:/{}?-]*[-_.:/][a-z0-9_.:/{}?-]*"', lambda m: re.sub(r"[^\n]", " ", m.group(0)), strings
    )
    comment_lines = comments.split("\n")
    problems = []
    for rule in rules:
        layer = no_ids if rule["skip_ids"] else layers[rule["where"]]
        for number, line in enumerate(layer.split("\n"), 1):
            for hit in rule["regex"].finditer(line):
                if rule["waivable"] and any(
                    m.group(1) == rule["name"]
                    for m in WAIVER.finditer(comment_lines[number - 1])
                ):
                    continue
                problems.append(
                    f"{path}:{number}: {rule['name']}: {hit.group(0)!r}: {rule['message']}"
                )
    return problems


def check_tree() -> list[str]:
    rules = load_rules(RULES_FILE.read_text(), glossary_avoid(GLOSSARY.read_text()))
    problems = []
    for crate in ui_roots():
        src = ROOT / "crates" / crate / "src"
        if not src.is_dir():
            raise LintError(f"{src.relative_to(ROOT)} is not a directory")
        files = sorted(src.rglob("*.rs"))
        if not files:
            raise LintError(f"{src.relative_to(ROOT)} holds no .rs file")
        for file in files:
            problems += check_source(
                str(file.relative_to(ROOT)), file.read_text(), rules
            )
    return problems


def self_test() -> list[str]:
    failures: list[str] = []
    rules = load_rules(
        RULES_FILE.read_text(),
        ["Discussion"],
    )
    rules += load_rules(
        '[rule.read-only]\nkind="string"\npattern=\'\\bread-only\\b\'\n', []
    )
    names = {r["name"] for r in rules}
    for needed in ("avoid-word", "fn-can", "cursor-pointer", "raw-px", "read-only"):
        if needed not in names:
            failures.append(f"self-test: rule {needed} is not in the rule file")

    def expect(label: str, source: str, wanted: list[tuple[int, str]]) -> None:
        found = [
            (int(p.split(":")[1]), p.split(": ")[1])
            for p in check_source("t.rs", source, rules)
        ]
        if found != wanted:
            failures.append(f"self-test {label}: wanted {wanted}, got {found}")

    expect("avoid word in a string", 'let a = "Discussion tab";', [(1, "avoid-word")])
    expect("avoid word any case, whole word", 'x("a discussion"); y("Discussions");', [(1, "avoid-word")])
    expect("avoid word in code or comment is fine", "fn discussion() {} // Discussion", [])
    expect("an id is not text", 'Button::new("proofread-discussion-retry")', [])
    expect("ids by their separators", 'a("discussion.retry"); b("tab:discussion"); c("x/discussion")', [])
    expect("a bare lowercase word is text", 'Button::new("discussion")', [(1, "avoid-word")])
    expect("raw string", 'let a = r#"the "Discussion""#;', [(1, "avoid-word")])
    expect("escaped quote", 'let a = "\\" Discussion";', [(1, "avoid-word")])
    expect("char quote does not open a string", "let a = '\"'; let b = \"ok\";", [])
    expect("read-only", '\nlet a = "read-only";', [(2, "read-only")])
    expect("read-only in a comment", "// read-only", [])
    expect("fn can_", "fn can_send() {}", [(1, "fn-can")])
    expect("can_ elsewhere", "fn scan_it() {} let can_x = 1;", [])
    expect("cursor_pointer", "div().cursor_pointer()", [(1, "cursor-pointer")])
    expect("cursor_pointer in a string", 'let a = "cursor_pointer";', [])
    expect("raw px", "\n.w(px(4.0))", [(2, "raw-px")])
    expect("px waived", ".w(px(4.0)) // house-lint: allow raw-px the gutter is 4 wide", [])
    expect("waiver needs a reason", ".w(px(4.0)) // house-lint: allow raw-px", [(1, "raw-px")])
    expect("waiver names the rule", ".w(px(4.0)) // house-lint: allow fn-can why", [(1, "raw-px")])
    expect("px method", "a.px(1); a.b.px(2);", [])
    expect("px in a block comment", "/* px(3) /* nested */ px(4) */ x", [])
    expect("px after a block comment", "/* c */ px(3)", [(1, "raw-px")])
    expect("lifetime is not a char", "fn f<'a>(x: &'a str) { px(1) }", [(1, "raw-px")])

    try:
        roots = ui_roots()
    except LintError as error:
        failures.append(f"self-test roots: {error}")
    else:
        for crate in ("proofread", "proofread-ui-reader"):
            if crate not in roots:
                failures.append(f"self-test roots: {crate} missing from ROOTS: {roots}")
    if "Discussion" not in glossary_avoid(GLOSSARY.read_text()):
        failures.append("self-test: GLOSSARY.md no longer marks Discussion as _Avoid_")
    try:
        load_rules('[rule.x]\nkind="bogus"\n', [])
        failures.append("self-test: an unknown rule kind was accepted")
    except LintError:
        pass
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--self-test", action="store_true", help="Check this script.")
    arguments = parser.parse_args()
    if arguments.self_test:
        failures = self_test()
        for failure in failures:
            print(failure, file=sys.stderr)
        if failures:
            return 1
        print("house lints: self-test passed")
        return 0
    try:
        problems = check_tree()
    except LintError as error:
        print(f"house lints: {error}", file=sys.stderr)
        return 1
    for problem in problems:
        print(f"house lints: {problem}", file=sys.stderr)
    if problems:
        return 1
    print("house lints: the interface sources hold every rule")
    return 0


if __name__ == "__main__":
    sys.exit(main())
