//! What may be sent to a forge's GraphQL address. Reads and changes go to the
//! same address with the same method, so the path says nothing about what a
//! request does: the document is read here instead.

use serde_json::Value as Json;

/// The addresses a GraphQL document may be sent to, under the provider's API.
/// Anywhere else a `POST` could be a change the document does not describe.
const PATHS: [&str; 2] = ["/graphql", "/api/graphql"];

const MAX_DOCUMENT: usize = 8_000;

/// A change to a thread or a comment that carries no text of the reviewer's,
/// so it is sent when it is asked for, without showing it first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act<'a> {
    Resolve {
        thread: &'a str,
        resolved: bool,
    },
    React {
        comment: &'a str,
        key: &'a str,
        add: bool,
    },
}

impl<'a> Act<'a> {
    /// The forge's own fields that make exactly this change.
    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Resolve { resolved: true, .. } => &["resolveReviewThread"],
            Self::Resolve {
                resolved: false, ..
            } => &["unresolveReviewThread"],
            Self::React { add: true, .. } => &["addReaction"],
            Self::React { add: false, .. } => &["removeReaction"],
        }
    }

    fn values(self) -> Vec<&'a str> {
        match self {
            Self::Resolve { thread, .. } => vec![thread],
            Self::React { comment, key, .. } => vec![comment, key],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token<'a> {
    Name(&'a str),
    Mark(char),
}

/// A document's names and marks. What could hide a value or a name from this
/// reading is refused: text, comments, numbers and directives. A provider puts
/// its values in the variables.
fn tokens(document: &str) -> Result<Vec<Token<'_>>, String> {
    if document.len() > MAX_DOCUMENT {
        return Err(format!("the document is larger than {MAX_DOCUMENT} bytes"));
    }
    let mut found = Vec::new();
    let mut rest = document;
    while let Some(next) = rest.chars().next() {
        if next.is_ascii_whitespace() || next == ',' {
            rest = &rest[1..];
        } else if next.is_ascii_alphabetic() || next == '_' {
            let end = rest
                .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                .unwrap_or(rest.len());
            found.push(Token::Name(&rest[..end]));
            rest = &rest[end..];
        } else if matches!(
            next,
            '{' | '}' | '(' | ')' | ':' | '$' | '!' | '[' | ']' | '.'
        ) {
            found.push(Token::Mark(next));
            rest = &rest[1..];
        } else {
            return Err(format!(
                "the document holds {next:?}; values belong in its variables"
            ));
        }
    }
    Ok(found)
}

/// The tokens inside the mark that opens at `at`, and where it closes.
fn inside<'t, 'a>(
    tokens: &'t [Token<'a>],
    at: usize,
    open: char,
    close: char,
) -> Option<(&'t [Token<'a>], usize)> {
    if tokens.get(at) != Some(&Token::Mark(open)) {
        return None;
    }
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(at) {
        if *token == Token::Mark(open) {
            depth += 1;
        } else if *token == Token::Mark(close) {
            depth -= 1;
            if depth == 0 {
                return Some((&tokens[at + 1..index], index));
            }
        }
    }
    None
}

/// What the document's one operation asks for: the tokens between its outermost
/// braces. A document of several operations, or of another kind, is refused.
fn only_operation<'t, 'a>(tokens: &'t [Token<'a>], kind: &str) -> Result<&'t [Token<'a>], String> {
    let refused = || format!("the document must be one {kind} and nothing else");
    if tokens.first() != Some(&Token::Name(kind)) {
        return Err(refused());
    }
    let mut at = 1;
    if matches!(tokens.get(at), Some(Token::Name(_))) {
        at += 1;
    }
    if tokens.get(at) == Some(&Token::Mark('(')) {
        at = inside(tokens, at, '(', ')').ok_or_else(refused)?.1 + 1;
    }
    let (selection, end) = inside(tokens, at, '{', '}').ok_or_else(refused)?;
    if end + 1 != tokens.len() || selection.is_empty() {
        return Err(refused());
    }
    Ok(selection)
}

pub(crate) fn check_path(path: &str) -> Result<(), String> {
    if PATHS.contains(&path) {
        Ok(())
    } else {
        Err(format!(
            "a GraphQL document goes to {} and nowhere else",
            PATHS.join(" or ")
        ))
    }
}

pub(crate) fn check_read(document: &str) -> Result<(), String> {
    only_operation(&tokens(document)?, "query").map(|_| ())
}

/// Whether `body` makes exactly `act`: one change, of the kind that was asked
/// for, with no values but the thread's or the comment's own name and the
/// reaction.
pub(crate) fn check_act(body: &Json, act: Act) -> Result<(), String> {
    let Some(fields) = body.as_object() else {
        return Err("the body must be an object".to_owned());
    };
    let (Some(document), Some(variables), 2) = (
        fields.get("query").and_then(Json::as_str),
        fields.get("variables").and_then(Json::as_object),
        fields.len(),
    ) else {
        return Err("the body must be a `query` and its `variables`".to_owned());
    };
    let tokens = tokens(document)?;
    let selection = only_operation(&tokens, "mutation")?;
    let wanted = act.fields();
    let Some(Token::Name(name)) = selection.first() else {
        return Err("the change is not named".to_owned());
    };
    if !wanted.contains(name) {
        return Err(format!(
            "the change is `{name}`, not {}",
            wanted.join(" or ")
        ));
    }
    let Some((arguments, end)) = inside(selection, 1, '(', ')') else {
        return Err("the change must say what it is about".to_owned());
    };
    let Some((_, end)) = inside(selection, end + 1, '{', '}') else {
        return Err("the change must ask for what it made".to_owned());
    };
    if end + 1 != selection.len() {
        return Err("the document makes more than one change".to_owned());
    }
    // `name: $variable` or `name: {`: a value written in place is refused.
    for pair in arguments.windows(2) {
        if pair[0] == Token::Mark(':') && !matches!(pair[1], Token::Mark('$' | '{')) {
            return Err("the change holds a value that is not a variable".to_owned());
        }
    }
    let mut given: Vec<&str> = variables
        .values()
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| "a variable is not text".to_owned())
        })
        .collect::<Result<_, _>>()?;
    let mut asked = act.values();
    given.sort_unstable();
    asked.sort_unstable();
    if given != asked {
        return Err("the change is not about what the reviewer chose".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOLVE: &str = "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) \
                           { thread { id isResolved } } }";

    const ASKED: Act = Act::Resolve {
        thread: "T1",
        resolved: true,
    };

    fn body(document: &str, variables: Json) -> Json {
        serde_json::json!({"query": document, "variables": variables})
    }

    #[test]
    fn a_read_is_one_query_and_nothing_that_could_change_anything() {
        for good in [
            "query { viewer { login } }",
            "query Threads($o: String!, $n: Int!) { repository(owner: $o) { pullRequest(number: $n) { id } } }",
            "query($i: [ID!]!) { nodes(ids: $i) { id ... on User { login } } }",
        ] {
            assert_eq!(check_read(good), Ok(()), "{good}");
        }
        for bad in [
            RESOLVE,
            "subscription { x }",
            "{ viewer { login } }",
            "query { a } mutation { b }",
            "mutation { b } query { a }",
            "query { a } query { b }",
            "query { a",
            "query { a } }",
            "query { }",
            "query { ...F } fragment F on Query { a }",
            "query @skip { a }",
            "query { a(x: \"} mutation {\") }",
            "query { a } # mutation",
            "",
        ] {
            assert!(check_read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_document_goes_only_to_a_graphql_address() {
        assert!(check_path("/graphql").is_ok());
        assert!(check_path("/api/graphql").is_ok());
        for bad in ["/repos/octo/graphql", "/graphql/", "/user", "/graphql?x=1"] {
            assert!(check_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_change_is_the_one_asked_for_about_the_thread_that_was_chosen() {
        let id = serde_json::json!({"id": "T1"});
        assert_eq!(check_act(&body(RESOLVE, id.clone()), ASKED), Ok(()));
        for (why, document) in [
            (
                "another change",
                "mutation($id: ID!) { deleteRef(input: {refId: $id}) { x } }",
            ),
            (
                "the opposite change",
                "mutation($id: ID!) { unresolveReviewThread(input: {threadId: $id}) { x } }",
            ),
            (
                "a second change",
                "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) { x } \
                 deleteRef(input: {refId: $id}) { x } }",
            ),
            (
                "another change under the right name",
                "mutation($id: ID!) { resolveReviewThread: deleteRef(input: {refId: $id}) { x } }",
            ),
            (
                "a second change inside a fragment",
                "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) { x } \
                 ... on Mutation { deleteRef(input: {refId: $id}) { x } } }",
            ),
            (
                "a change inside a fragment",
                "mutation($id: ID!) { ... on Mutation { resolveReviewThread(input: \
                 {threadId: $id}) { x } } }",
            ),
            (
                "a second operation",
                "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) { x } } \
                 mutation { b }",
            ),
            (
                "a value written in place",
                "mutation($id: ID!) { resolveReviewThread(input: {threadId: OTHER, x: $id}) { x } }",
            ),
            (
                "text written in place",
                "mutation($id: ID!) { resolveReviewThread(input: {threadId: \"T2\"}) { x } }",
            ),
            ("a read", "query { resolveReviewThread(input: {}) { x } }"),
        ] {
            assert!(
                check_act(&body(document, id.clone()), ASKED).is_err(),
                "{why}"
            );
        }
        for variables in [
            serde_json::json!({"id": "T2"}),
            serde_json::json!({"id": "T1", "other": "T2"}),
            serde_json::json!({"id": 1}),
            serde_json::json!({}),
        ] {
            assert!(
                check_act(&body(RESOLVE, variables.clone()), ASKED).is_err(),
                "{variables}"
            );
        }
        let mut extra = body(RESOLVE, id);
        extra["operationName"] = "x".into();
        assert!(check_act(&extra, ASKED).is_err(), "nothing else is sent");
    }

    #[test]
    fn a_reaction_names_its_comment_and_its_kind_and_removing_is_not_adding() {
        let document = |field: &str| {
            format!(
                "mutation($c: ID!, $r: ReactionContent!) {{ {field}(input: {{subjectId: $c, \
                 content: $r}}) {{ subject {{ id }} }} }}"
            )
        };
        let act = |add| Act::React {
            comment: "C1",
            key: "HEART",
            add,
        };
        let variables = serde_json::json!({"c": "C1", "r": "HEART"});
        let sent = |field: &str| body(&document(field), variables.clone());
        assert!(check_act(&sent("addReaction"), act(true)).is_ok());
        assert!(check_act(&sent("removeReaction"), act(false)).is_ok());
        assert!(check_act(&sent("addReaction"), act(false)).is_err());
        let other = serde_json::json!({"c": "C1", "r": "THUMBS_DOWN"});
        assert!(check_act(&body(&document("addReaction"), other), act(true)).is_err());
    }
}
