use proofread_comparison::ChangedLines;

/// Where a change's definition is looked for only in code: in prose and data a
/// line such as "class of service:" names nothing.
const WITHOUT_DEFINITIONS: [&str; 9] = [
    "json", "lock", "md", "markdown", "rst", "toml", "txt", "yaml", "yml",
];

const MODIFIERS: [&str; 20] = [
    "abstract",
    "async",
    "const",
    "declare",
    "default",
    "export",
    "extern",
    "final",
    "inline",
    "internal",
    "override",
    "partial",
    "private",
    "protected",
    "pub",
    "public",
    "sealed",
    "static",
    "unsafe",
    "virtual",
];

const KEYWORDS: [&str; 14] = [
    "class",
    "def",
    "enum",
    "fn",
    "func",
    "function",
    "impl",
    "interface",
    "mod",
    "module",
    "namespace",
    "object",
    "struct",
    "trait",
];

/// The definition each change is inside, such as `fn load`, read from the
/// indentation of the patch's own lines. A change whose definition begins above
/// the patch's first line has none.
pub(crate) fn scopes(path: &str, patch: &str, changes: &[ChangedLines]) -> Vec<Option<String>> {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    if extension.is_none_or(|extension| WITHOUT_DEFINITIONS.contains(&extension)) {
        return vec![None; changes.len()];
    }
    let mut found = vec![None; changes.len()];
    let mut open: Vec<(usize, String)> = Vec::new();
    let mut next = 0;
    let mut waiting = false;
    let mut in_hunk = false;
    let (mut original, mut modified) = (0, 0);
    for line in patch.lines() {
        if let Some(starts) = crate::lines::hunk_header(line) {
            (original, modified) = starts;
            in_hunk = true;
            open.clear();
            continue;
        }
        if !in_hunk {
            continue;
        }
        let mut characters = line.chars();
        let kind = characters.next().unwrap_or(' ');
        let text = characters.as_str();
        if !matches!(kind, ' ' | '+' | '-') {
            continue;
        }
        while let Some(change) = changes.get(next) {
            let begins = match kind {
                '-' => !change.original().is_empty() && change.original().start() == original,
                '+' => !change.modified().is_empty() && change.modified().start() == modified,
                _ => false,
            };
            if !begins {
                break;
            }
            waiting = true;
            next += 1;
        }
        original += usize::from(kind != '+');
        modified += usize::from(kind != '-');
        if text.trim().is_empty() {
            continue;
        }
        let indent = text.len() - text.trim_start().len();
        if waiting {
            found[next - 1] = open
                .iter()
                .rev()
                .find(|(at, _)| *at < indent)
                .map(|(_, name)| name.clone());
            waiting = false;
        }
        if kind == '-' {
            continue;
        }
        // A signature spread over lines closes at its own indentation.
        if !text.trim_start().starts_with([')', '{']) && !text.trim_start().starts_with("where") {
            while open.last().is_some_and(|(at, _)| *at >= indent) {
                open.pop();
            }
        }
        if let Some(name) = definition(text) {
            open.push((indent, name));
        }
    }
    found
}

fn definition(text: &str) -> Option<String> {
    let text = text.trim();
    if text.ends_with(';') || !text.contains(['(', '{', ':', '<']) {
        return None;
    }
    let mut rest = text;
    loop {
        let end = rest
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        let word = &rest[..end];
        let after = &rest[end..];
        if KEYWORDS.contains(&word) && after.starts_with([' ', '<']) {
            return named(word, after);
        }
        if !MODIFIERS.contains(&word) {
            return None;
        }
        // `pub(crate)` and `extern "C"` carry something of their own.
        let after = after.trim_start();
        rest = match after.chars().next()? {
            '(' => after.split_once(')')?.1,
            '"' => after[1..].split_once('"')?.1,
            _ => after,
        }
        .trim_start();
    }
}

fn named(keyword: &str, after: &str) -> Option<String> {
    let after = after.trim();
    let name = if keyword == "impl" {
        after
            .split('{')
            .next()?
            .split(" where ")
            .next()?
            .trim_end()
            .to_owned()
    } else {
        // A Go method names its receiver first.
        let after = match after.strip_prefix('(') {
            Some(receiver) => receiver.split_once(')')?.1.trim_start(),
            None => after,
        };
        after
            .chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
            .collect()
    };
    (!name.is_empty()).then(|| match name.starts_with('<') {
        true => format!("{keyword}{name}"),
        false => format!("{keyword} {name}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::LineSpan;

    /// Each changed run of a one-hunk patch, as a comparison tool reports them.
    fn scopes_of(path: &str, body: &str) -> Vec<Option<String>> {
        let mut changes = Vec::new();
        let (mut old, mut new) = (1, 1);
        let mut run: Option<(usize, usize)> = None;
        for line in body.lines().chain([" "]) {
            match line.chars().next() {
                Some('-') => {
                    run.get_or_insert((old, new));
                    old += 1;
                }
                Some('+') => {
                    run.get_or_insert((old, new));
                    new += 1;
                }
                _ => {
                    if let Some((from, to)) = run.take() {
                        changes.push(ChangedLines::new(
                            LineSpan::new(from, old - from),
                            LineSpan::new(to, new - to),
                        ));
                    }
                    old += 1;
                    new += 1;
                }
            }
        }
        scopes(path, &format!("@@ -1,9 +1,9 @@\n{body}"), &changes)
    }

    fn named(names: &[Option<&str>]) -> Vec<Option<String>> {
        names.iter().map(|name| name.map(str::to_owned)).collect()
    }

    #[test]
    fn a_change_names_the_innermost_definition_around_it() {
        let body = " use std::fs;\n-use a;\n+use b;\n impl<T> Store for Draft<T> {\n+    const N: u8 = 1;\n     pub(crate) async fn load(\n         key: &str,\n     ) -> Draft {\n-        read(key)\n+        read_all(key)\n     }\n \n+    // between\n     fn other() {}\n }\n+fn last() {}\n";
        assert_eq!(
            scopes_of("src/a.rs", body),
            named(&[
                None,
                Some("impl<T> Store for Draft<T>"),
                Some("fn load"),
                Some("impl<T> Store for Draft<T>"),
                None,
            ])
        );
    }

    #[test]
    fn other_languages_name_theirs() {
        let python = " class Reader:\n     def read(self):\n+        return 1\n";
        assert_eq!(scopes_of("a.py", python), named(&[Some("def read")]));
        let go = " func (r *Reader) Read(p []byte) int {\n-\treturn 0\n+\treturn 1\n }\n";
        assert_eq!(scopes_of("a.go", go), named(&[Some("func Read")]));
        let script = " export default function load() {\n+  go();\n }\n";
        assert_eq!(scopes_of("a.ts", script), named(&[Some("function load")]));
    }

    #[test]
    fn prose_and_declarations_without_a_body_name_nothing() {
        assert_eq!(
            scopes_of("a.md", " class of service:\n+    more\n"),
            named(&[None])
        );
        assert_eq!(
            scopes_of("a.rs", " mod tests;\n+    stray\n"),
            named(&[None])
        );
    }
}
