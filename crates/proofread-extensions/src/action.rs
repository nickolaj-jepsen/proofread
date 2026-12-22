use std::cell::RefCell;
use std::rc::Rc;

use gpui_shell::{ComponentDataValue, HostArguments, HostError, HostResult, HostValue};
use proofread_review::{HandoffFinding, HandoffRepository, HandoffRevisions};
use serde_json::{Value, json};

use crate::bridge::BridgeState;

pub const ACTION_HOST_FUNCTION: &str = "register_finding_action";

pub const ACTION_COMPONENT: &str = "FindingActionHandler";

pub const ACTION_REQUEST_SCHEMA: &str = "proofread.finding-action-request/1";

pub const ACTION_RESULT_SCHEMA: &str = "proofread.finding-action-result/1";

pub const ACTION_CONTRACT_VERSION: u32 = 1;

/// The most characters a suggested text may hold (the editor's own bound for a
/// finding).
pub const MAX_SUGGESTION_CHARS: usize = 8_000;

pub const MAX_COPY_BYTES: usize = 16 * 1024;

const MAX_ACTION_ID: usize = 64;

pub const MAX_ACTION_TITLE: usize = 40;

pub const ACTION_EFFECTS: [&str; 2] = ["suggest-text", "copy-text"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindingAction {
    id: String,
    title: String,
    plugin: String,
}

impl FindingAction {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    pub fn key(&self) -> String {
        action_key(&self.plugin, &self.id)
    }
}

fn action_key(plugin: &str, id: &str) -> String {
    format!("{plugin}/{id}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionSubject {
    repository: HandoffRepository,
    revisions: HandoffRevisions,
    finding: HandoffFinding,
    origin: Option<(String, u64)>,
    edited_by_reviewer: bool,
}

impl ActionSubject {
    /// `origin` is the title of the plugin and the run that wrote it, when a
    /// background run did.
    pub fn new(
        repository: HandoffRepository,
        revisions: HandoffRevisions,
        finding: HandoffFinding,
        origin: Option<(String, u64)>,
        edited_by_reviewer: bool,
    ) -> Self {
        Self {
            repository,
            revisions,
            finding,
            origin,
            edited_by_reviewer,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ActionEffect {
    SuggestText(String),
    CopyText(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ActionState {
    Idle,
    Preparing {
        key: String,
        invocation: u64,
    },
    Ready {
        key: String,
        invocation: u64,
        effect: ActionEffect,
    },
    Failed {
        key: String,
        invocation: u64,
        message: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct ActionAsk {
    generation: u64,
    invocation: u64,
    key: String,
    id: String,
    title: String,
    subject: ActionSubject,
}

impl ActionAsk {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn json(&self) -> String {
        request_json(self).to_string()
    }
}

fn request_json(ask: &ActionAsk) -> Value {
    let subject = &ask.subject;
    let mut finding = crate::handoff::finding_json(&subject.finding);
    if let Value::Object(object) = &mut finding {
        object.insert(
            "origin".to_owned(),
            match &subject.origin {
                Some((plugin, run)) => json!({ "plugin": plugin, "run": run }),
                None => Value::Null,
            },
        );
        object.insert(
            "edited_by_reviewer".to_owned(),
            json!(subject.edited_by_reviewer),
        );
    }
    json!({
        "schema": ACTION_REQUEST_SCHEMA,
        "request": ask.generation,
        "action": { "id": ask.id, "title": ask.title },
        "review": {
            "repository": crate::handoff::repository_json(&subject.repository),
            "revisions": crate::handoff::revisions_json(&subject.revisions),
        },
        "finding": finding,
    })
}

struct OwnedAction {
    action: FindingAction,
    session: u64,
}

enum Outcome {
    Effect(ActionEffect),
    Failed(String),
}

#[derive(Default)]
pub(crate) struct ActionFamily {
    actions: Vec<OwnedAction>,
    generation: u64,
    ask: Option<ActionAsk>,
    outcome: Option<Outcome>,
    dropped: usize,
}

impl ActionFamily {
    pub(crate) fn register(
        &mut self,
        plugin: &str,
        session: u64,
        id: &str,
        title: &str,
    ) -> Result<u64, String> {
        let id = id.trim();
        if id.is_empty()
            || id.len() > MAX_ACTION_ID
            || !id
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "._-".contains(ch))
            || !id
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        {
            return Err(format!(
                "a finding action id must be at most {MAX_ACTION_ID} lowercase letters, digits, \
                 `.`, `-` or `_`, and start with a letter or digit; got {id:?}"
            ));
        }
        let title = title.trim();
        if title.is_empty()
            || title.chars().count() > MAX_ACTION_TITLE
            || title.chars().any(char::is_control)
        {
            return Err(format!(
                "a finding action needs a printable title of at most {MAX_ACTION_TITLE} characters"
            ));
        }
        if self
            .actions
            .iter()
            .any(|held| held.action.plugin == plugin && held.action.id == id)
        {
            return Err(format!(
                "`{plugin}` already declared the finding action `{id}`"
            ));
        }
        self.actions.push(OwnedAction {
            action: FindingAction {
                id: id.to_owned(),
                title: title.to_owned(),
                plugin: plugin.to_owned(),
            },
            session,
        });
        Ok(session)
    }

    pub(crate) fn unload(&mut self, plugin: &str) {
        self.actions.retain(|held| held.action.plugin != plugin);
        if self
            .ask
            .as_ref()
            .is_some_and(|ask| self.get(&ask.key).is_none())
        {
            self.forget();
        }
    }

    pub(crate) fn actions(&self) -> Vec<FindingAction> {
        self.actions
            .iter()
            .map(|held| held.action.clone())
            .collect()
    }

    fn get(&self, key: &str) -> Option<&OwnedAction> {
        self.actions.iter().find(|held| held.action.key() == key)
    }

    pub(crate) fn for_surface(&self, id: &str, token: u64) -> Option<&FindingAction> {
        self.actions
            .iter()
            .find(|held| held.action.id == id && held.session == token)
            .map(|held| &held.action)
    }

    pub(crate) fn invoke(
        &mut self,
        key: &str,
        invocation: u64,
        subject: ActionSubject,
    ) -> Result<(), String> {
        let Some(owned) = self.get(key) else {
            return Err(format!("there is no finding action `{key}`"));
        };
        let (id, title) = (owned.action.id.clone(), owned.action.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.ask = Some(ActionAsk {
            generation: self.generation,
            invocation,
            key: key.to_owned(),
            id,
            title,
            subject,
        });
        self.outcome = None;
        Ok(())
    }

    pub(crate) fn forget(&mut self) -> bool {
        let held = self.ask.is_some() || self.outcome.is_some();
        self.generation = self.generation.wrapping_add(1).max(1);
        self.ask = None;
        self.outcome = None;
        held
    }

    pub(crate) fn current(&self) -> Option<&ActionAsk> {
        self.ask.as_ref()
    }

    pub(crate) fn is_settled(&self) -> bool {
        self.outcome.is_some()
    }

    fn owns(&self, token: u64, generation: u64) -> bool {
        token != 0
            && self.ask.as_ref().is_some_and(|ask| {
                ask.generation == generation
                    && self.get(&ask.key).is_some_and(|held| held.session == token)
            })
    }

    pub(crate) fn store(&mut self, token: u64, generation: u64, effect: ActionEffect) -> bool {
        if !self.owns(token, generation) {
            return false;
        }
        self.outcome = Some(Outcome::Effect(effect));
        true
    }

    pub(crate) fn fail(&mut self, token: u64, generation: u64, message: String) -> bool {
        if !self.owns(token, generation) {
            return false;
        }
        self.outcome = Some(Outcome::Failed(message));
        true
    }

    pub(crate) fn note_dropped(&mut self) {
        self.dropped += 1;
    }

    pub(crate) fn dropped(&self) -> usize {
        self.dropped
    }

    pub(crate) fn state(&self) -> ActionState {
        let Some(ask) = self.ask.as_ref() else {
            return ActionState::Idle;
        };
        let (key, invocation) = (ask.key.clone(), ask.invocation);
        match &self.outcome {
            None => ActionState::Preparing { key, invocation },
            Some(Outcome::Effect(effect)) => ActionState::Ready {
                key,
                invocation,
                effect: effect.clone(),
            },
            Some(Outcome::Failed(message)) => ActionState::Failed {
                key,
                invocation,
                message: message.clone(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Stale,
    Refused(String),
}

fn describe(value: &ComponentDataValue) -> &'static str {
    match value {
        ComponentDataValue::Null => "null",
        ComponentDataValue::Boolean(_) => "a boolean",
        ComponentDataValue::Number(_) => "a number",
        ComponentDataValue::String(_) => "a string",
        ComponentDataValue::Array(_) => "an array",
        ComponentDataValue::Object(_) => "an object",
    }
}

pub(crate) fn validate_answer(
    value: &ComponentDataValue,
    ask: &ActionAsk,
) -> Result<ActionEffect, Refusal> {
    let refused = |message: String| Refusal::Refused(message);
    let ComponentDataValue::Object(fields) = value else {
        return Err(refused(format!(
            "the action answer must be an object, got {}",
            describe(value)
        )));
    };
    for (name, _) in fields {
        if !["schema", "request", "effect", "text"].contains(&name.as_str()) {
            return Err(refused(format!(
                "the action answer has unknown field `{name}`"
            )));
        }
    }
    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .ok_or_else(|| refused(format!("the action answer is missing `{name}`")))
    };
    let string = |name: &str| match field(name)? {
        ComponentDataValue::String(text) => Ok(text.clone()),
        other => Err(refused(format!(
            "`{name}` must be a string, got {}",
            describe(other)
        ))),
    };
    let schema = string("schema")?;
    if schema != ACTION_RESULT_SCHEMA {
        return Err(refused(format!(
            "the action answer schema is `{schema}`, expected `{ACTION_RESULT_SCHEMA}`"
        )));
    }
    match field("request")? {
        ComponentDataValue::Number(number)
            if number.is_finite() && number.fract() == 0. && *number >= 1. =>
        {
            if *number as u64 != ask.generation {
                return Err(Refusal::Stale);
            }
        }
        other => {
            return Err(refused(format!(
                "`request` must be a whole request generation, got {}",
                describe(other)
            )));
        }
    }
    let effect = string("effect")?;
    if !ACTION_EFFECTS.contains(&effect.as_str()) {
        return Err(refused(format!(
            "`{effect}` is not an effect of this contract; the effects are {}",
            ACTION_EFFECTS
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(" and ")
        )));
    }
    let text = string("text")?;
    if text.trim().is_empty() {
        return Err(refused("the action answer has no text".to_owned()));
    }
    if let Some(bad) = text
        .chars()
        .find(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
    {
        return Err(refused(format!(
            "the action answer holds the unprintable character U+{:04X}",
            bad as u32
        )));
    }
    if effect == "suggest-text" {
        if text.chars().count() > MAX_SUGGESTION_CHARS {
            return Err(refused(format!(
                "a suggested text is at most {MAX_SUGGESTION_CHARS} characters; this one has {}",
                text.chars().count()
            )));
        }
        Ok(ActionEffect::SuggestText(text))
    } else {
        if text.len() > MAX_COPY_BYTES {
            return Err(refused(format!(
                "a text to copy is at most {} KiB; this one is {} KiB",
                MAX_COPY_BYTES / 1024,
                text.len().div_ceil(1024)
            )));
        }
        Ok(ActionEffect::CopyText(text))
    }
}

pub(crate) fn register_action(
    bridge: &Rc<RefCell<BridgeState>>,
    arguments: &HostArguments,
) -> HostResult {
    let id = arguments.string(0)?;
    let title = arguments.string(1)?;
    let session = bridge
        .borrow_mut()
        .register_finding_action(id, title)
        .map_err(HostError::new)?;
    Ok(HostValue::from(session))
}

#[cfg(test)]
mod tests {
    use proofread_comparison::PinnedRevision;
    use proofread_comparison::Side;
    use proofread_review::{HandoffComparison, HandoffPlace, HandoffSnippet, HandoffStanding};

    use super::*;

    const BASE: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
    const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";

    fn subject(text: &str) -> ActionSubject {
        ActionSubject::new(
            HandoffRepository::Local {
                name: "project".to_owned(),
                remotes: Vec::new(),
            },
            HandoffRevisions {
                comparison: HandoffComparison::TipToTip,
                base: PinnedRevision::new("main", BASE),
                head: PinnedRevision::new("feature", HEAD),
                merge_base: None,
                since: None,
            },
            HandoffFinding {
                text: text.to_owned(),
                place: HandoffPlace::Line {
                    path: "src/lib.rs".to_owned(),
                    old_path: None,
                    side: Side::Modified,
                    first: 2,
                    line: 2,
                    snippet: HandoffSnippet {
                        first_line: 1,
                        lines: vec!["a".into(), "b".into(), "c".into()],
                        focus_start: 1,
                        focus: 1,
                    },
                },
                standing: HandoffStanding::AsWritten,
                written_against: None,
            },
            Some(("Example analyzer".to_owned(), 3)),
            true,
        )
    }

    fn family() -> ActionFamily {
        let mut family = ActionFamily::default();
        family
            .register("plug", 7, "mark-as-nit", "Mark as nit")
            .unwrap();
        family
    }

    fn string(text: &str) -> ComponentDataValue {
        ComponentDataValue::String(text.into())
    }

    fn answer(generation: f64, effect: &str, text: &str) -> ComponentDataValue {
        ComponentDataValue::Object(vec![
            ("schema".into(), string(ACTION_RESULT_SCHEMA)),
            ("request".into(), ComponentDataValue::Number(generation)),
            ("effect".into(), string(effect)),
            ("text".into(), string(text)),
        ])
    }

    fn invoked(family: &mut ActionFamily, text: &str) -> ActionAsk {
        family.invoke("plug/mark-as-nit", 1, subject(text)).unwrap();
        family.current().unwrap().clone()
    }

    #[test]
    fn the_request_holds_one_finding_and_the_review_identity_and_nothing_else() {
        let mut family = family();
        let ask = invoked(&mut family, "the only finding");
        let parsed: Value = serde_json::from_str(&ask.json()).unwrap();
        let mut keys: Vec<_> = parsed.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["action", "finding", "request", "review", "schema"]);
        let mut review: Vec<_> = parsed["review"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        review.sort();
        assert_eq!(review, ["repository", "revisions"]);
        assert_eq!(parsed["review"]["revisions"]["head"]["id"], HEAD);
        let finding = &parsed["finding"];
        assert_eq!(finding["text"], "the only finding");
        assert_eq!(finding["scope"], "line");
        assert_eq!(finding["path"], "src/lib.rs");
        assert_eq!(finding["side"], "modified");
        assert_eq!(finding["line"], 2);
        assert_eq!(finding["snippet"]["lines"][1], "b");
        assert_eq!(finding["origin"]["plugin"], "Example analyzer");
        assert_eq!(finding["edited_by_reviewer"], true);
        let text = ask.json();
        for absent in ["selected", "summary", "coverage", "published", "token"] {
            assert!(!text.contains(absent), "{absent}: {text}");
        }
    }

    #[test]
    fn only_the_two_inert_effects_exist_and_each_is_checked() {
        let mut family = family();
        let ask = invoked(&mut family, "x");
        let generation = ask.generation() as f64;
        assert_eq!(
            validate_answer(&answer(generation, "suggest-text", "nit: x"), &ask),
            Ok(ActionEffect::SuggestText("nit: x".into()))
        );
        assert_eq!(
            validate_answer(&answer(generation, "copy-text", "TODO"), &ask),
            Ok(ActionEffect::CopyText("TODO".into()))
        );
        let refusal = |value: ComponentDataValue, why: &str| match validate_answer(&value, &ask) {
            Err(Refusal::Refused(message)) => {
                assert!(message.contains(why), "{why}: {message}");
            }
            other => panic!("{why}: {other:?}"),
        };
        for effect in [
            "select",
            "deselect",
            "select-for-github",
            "select-for-handoff",
            "submit",
            "reply",
            "export",
            "save-file",
            "mark-reviewed",
            "dismiss",
            "update-review",
            "remove-finding",
            "create-finding",
            "edit-finding",
        ] {
            refusal(
                answer(generation, effect, "text"),
                "the effects are `suggest-text` and `copy-text`",
            );
        }
        refusal(ComponentDataValue::Null, "must be an object");
        refusal(answer(generation, "copy-text", "  \n"), "no text");
        refusal(answer(generation, "copy-text", "bell\u{7}"), "unprintable");
        refusal(
            answer(
                generation,
                "suggest-text",
                &"x".repeat(MAX_SUGGESTION_CHARS + 1),
            ),
            "at most 8000 characters",
        );
        assert!(
            validate_answer(
                &answer(
                    generation,
                    "suggest-text",
                    &"x".repeat(MAX_SUGGESTION_CHARS)
                ),
                &ask
            )
            .is_ok(),
            "the bound is inclusive"
        );
        refusal(
            answer(generation, "copy-text", &"x".repeat(MAX_COPY_BYTES + 1)),
            "at most 16 KiB",
        );
        assert!(
            validate_answer(
                &answer(generation, "copy-text", &"x".repeat(MAX_COPY_BYTES)),
                &ask
            )
            .is_ok()
        );
        assert!(validate_answer(&answer(generation, "copy-text", "tab\there\nüñí"), &ask).is_ok());
        let with = |name: &str, replacement: ComponentDataValue| {
            let ComponentDataValue::Object(fields) = answer(generation, "copy-text", "t") else {
                unreachable!()
            };
            ComponentDataValue::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| {
                        if key == name {
                            (key, replacement.clone())
                        } else {
                            (key, value)
                        }
                    })
                    .collect(),
            )
        };
        refusal(
            with("schema", string("proofread.finding-action-result/2")),
            "schema",
        );
        refusal(
            with("request", ComponentDataValue::Number(0.5)),
            "whole request",
        );
        refusal(
            with("text", ComponentDataValue::Number(1.)),
            "must be a string",
        );
        refusal(with("effect", ComponentDataValue::Null), "must be a string");
        let ComponentDataValue::Object(mut fields) = answer(generation, "copy-text", "t") else {
            unreachable!()
        };
        fields.push(("select".into(), ComponentDataValue::Boolean(true)));
        refusal(ComponentDataValue::Object(fields), "unknown field `select`");
        let ComponentDataValue::Object(mut fields) = answer(generation, "copy-text", "t") else {
            unreachable!()
        };
        fields.retain(|(name, _)| name != "effect");
        refusal(ComponentDataValue::Object(fields), "missing `effect`");
    }

    #[test]
    fn an_answer_for_an_older_request_is_stale_and_never_stored() {
        let mut family = family();
        let old = invoked(&mut family, "x");
        let current = invoked(&mut family, "x");
        assert!(
            current.generation() > old.generation(),
            "each invocation is a new request"
        );
        assert_eq!(
            validate_answer(&answer(old.generation() as f64, "copy-text", "t"), &current),
            Err(Refusal::Stale)
        );
        let effect = ActionEffect::CopyText("t".into());
        assert!(
            !family.store(7, old.generation(), effect.clone()),
            "old generation"
        );
        assert!(
            !family.store(8, current.generation(), effect.clone()),
            "another load"
        );
        assert!(matches!(
            family.state(),
            ActionState::Preparing { invocation: 1, .. }
        ));
        assert!(family.store(7, current.generation(), effect.clone()));
        assert!(matches!(
            family.state(),
            ActionState::Ready { effect: stored, .. } if stored == effect
        ));
    }

    #[test]
    fn unloading_removes_the_action_and_other_plugins_keep_theirs() {
        let mut family = family();
        family
            .register("other", 9, "mark-as-nit", "Mark as nit")
            .unwrap();
        family.register("other", 9, "todo", "Copy as TODO").unwrap();
        assert!(
            family.register("other", 9, "todo", "Again").is_err(),
            "one id once per plugin"
        );
        let keys: Vec<_> = family.actions().iter().map(FindingAction::key).collect();
        assert_eq!(
            keys,
            ["plug/mark-as-nit", "other/mark-as-nit", "other/todo"]
        );
        assert_eq!(family.for_surface("todo", 9).unwrap().plugin(), "other");
        assert!(family.for_surface("todo", 7).is_none());
        invoked(&mut family, "x");
        family.unload("plug");
        assert_eq!(
            family.state(),
            ActionState::Idle,
            "its request went with it"
        );
        assert_eq!(family.actions().len(), 2);
        assert!(family.invoke("plug/mark-as-nit", 2, subject("x")).is_err());
        assert!(family.invoke("other/todo", 2, subject("x")).is_ok());
        let generation = family.current().unwrap().generation();
        assert!(family.fail(9, generation, "it threw".into()));
        assert!(matches!(
            family.state(),
            ActionState::Failed { message, .. } if message == "it threw"
        ));
    }

    #[test]
    fn a_declaration_is_checked() {
        let mut family = ActionFamily::default();
        for (id, title) in [
            ("", "T"),
            ("Upper", "T"),
            ("-dash", "T"),
            ("has space", "T"),
            ("ok", ""),
            ("ok", "bell\u{7}"),
        ] {
            assert!(
                family.register("p", 1, id, title).is_err(),
                "{id:?} {title:?}"
            );
        }
        assert!(
            family
                .register("p", 1, "ok", &"x".repeat(MAX_ACTION_TITLE + 1))
                .is_err()
        );
        assert!(
            family
                .register("p", 1, "ok", &"x".repeat(MAX_ACTION_TITLE))
                .is_ok()
        );
    }
}
