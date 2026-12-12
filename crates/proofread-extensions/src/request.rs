//! One request lifecycle for the native surfaces a plugin answers.
//!
//! A contribution family that asks a plugin a question follows the same
//! sequence: the workspace asks it, the plugin's own view materializes the
//! host element, that element calls the plugin's function once with the
//! request, the host validates the answer against the contract, and stores it
//! only if it still answers the request that was asked. The file filter
//! (`filter_surface`) and the finding action (`action_surface`) each word their
//! own lines and decode their own results; this module owns the exchange they
//! share.
//!
//! An [`Authorized`] request is made from one coherent snapshot of the bridge:
//! the load token that issued the surface's access and a clone of the question
//! the workspace asked. The snapshot's borrow is released before the plugin
//! runs, so plugin code never holds the bridge, and what it does while it runs
//! (another question, an unload) is seen again when the answer is settled. A
//! family stores an answer only for the load and generation that own the
//! request, so an answer to a replaced or unloaded request changes nothing.
//!
//! Only a settlement that changed the family's state asks for a frame; a
//! pending answer, an answer for an older request, and an answer whose request
//! no longer exists wake nobody.

use gpui_kit::{App, Window};
use gpui_shell::{ComponentCallbackArgument, ComponentDataCallback, ComponentDataValue};

use crate::action::{ActionAsk, ActionEffect, ActionFamily};
use crate::filter::{FilterAsk, FilterFamily};

/// One question a plugin was asked, as a surface sees it.
///
/// The adapter's request types implement this; both hold the generation the
/// answer must echo and the document the plugin receives.
pub(crate) trait Ask {
    /// The generation of this question.
    fn generation(&self) -> u64;

    /// The request as the one JSON text the plugin's function receives.
    fn document(&self) -> String;
}

impl Ask for FilterAsk {
    fn generation(&self) -> u64 {
        FilterAsk::generation(self)
    }

    fn document(&self) -> String {
        self.json()
    }
}

impl Ask for ActionAsk {
    fn generation(&self) -> u64 {
        ActionAsk::generation(self)
    }

    fn document(&self) -> String {
        self.json()
    }
}

/// Why an answer did not keep the contract.
pub(crate) enum Rejected {
    /// The answer is for an older request: dropped without a message.
    Stale,
    /// The answer breaks the contract; the validator says why.
    Refused(String),
}

/// What the plugin's function said for the current request.
pub(crate) enum Answer<V> {
    /// Not ready: the surface asks again when its view next renders.
    Working,
    /// A valid answer, to store.
    Answered(V),
    /// The function failed, in its own words.
    Failed(String),
    /// The answer did not keep the contract, in the validator's words.
    Refused(String),
    /// The answer was for an older request than the current one.
    Stale,
}

/// What to do with the family once the plugin has answered, worded as the
/// adapter shows it.
pub(crate) enum Verdict<V> {
    /// Not ready: ask again when this view next renders.
    Working,
    /// A current answer that passed the contract.
    Keep(V),
    /// The function failed or its answer was refused; the text is shown.
    Reject(String),
    /// The answer was for an older request and is only counted.
    Drop,
}

/// Whether settling changed the family, and so whether the owner must be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    /// The family changed: the owner is told and the next frame shows it.
    Owner,
    /// Nothing changed: no notification and no frame are asked for.
    None,
}

impl Wake {
    /// Whether the owner must be told about this settlement.
    pub(crate) fn is_owner(self) -> bool {
        self == Self::Owner
    }

    /// Tells the workspace that showed this surface, and asks for the frame
    /// that shows what changed, when the settlement changed anything.
    ///
    /// The regions the answer reaches belong to the application root, which
    /// renders before a surface materializes: its observers learn of the change
    /// now and the next frame draws it. This must run with no borrow of the
    /// bridge held, so nothing the owner does can meet a borrowed state. A
    /// pending answer, an older answer, and an answer whose request another
    /// question or load replaced wake nobody, so this cannot loop.
    pub(crate) fn wake_owner(self, cx: &mut App) {
        if self.is_owner() {
            crate::bridge::ComparisonBridge::notify_owner(cx);
            cx.refresh_windows();
        }
    }
}

/// The family state a current answer settles into.
pub(crate) trait Settles<V> {
    /// Stores the answer for the request `token` and `generation` name.
    /// Returns whether this request still owned the family.
    fn store(&mut self, token: u64, generation: u64, answer: V) -> bool;

    /// Whether anything answered this request already.
    fn is_settled(&self) -> bool;
}

/// The family state a refusal or an older answer settles into.
pub(crate) trait Refuses {
    /// Stores the failure for the request `token` and `generation` name.
    /// Returns whether this request still owned the family.
    fn fail(&mut self, token: u64, generation: u64, message: String) -> bool;

    /// Counts an answer that was for an older request.
    fn note_dropped(&mut self);
}

impl Settles<Vec<String>> for FilterFamily {
    fn store(&mut self, token: u64, generation: u64, answer: Vec<String>) -> bool {
        FilterFamily::store(self, token, generation, answer)
    }

    fn is_settled(&self) -> bool {
        FilterFamily::is_settled(self)
    }
}

impl Refuses for FilterFamily {
    fn fail(&mut self, token: u64, generation: u64, message: String) -> bool {
        FilterFamily::fail(self, token, generation, message)
    }

    fn note_dropped(&mut self) {
        FilterFamily::note_dropped(self);
    }
}

impl Settles<ActionEffect> for ActionFamily {
    fn store(&mut self, token: u64, generation: u64, answer: ActionEffect) -> bool {
        ActionFamily::store(self, token, generation, answer)
    }

    fn is_settled(&self) -> bool {
        ActionFamily::is_settled(self)
    }
}

impl Refuses for ActionFamily {
    fn fail(&mut self, token: u64, generation: u64, message: String) -> bool {
        ActionFamily::fail(self, token, generation, message)
    }

    fn note_dropped(&mut self) {
        ActionFamily::note_dropped(self);
    }
}

/// One request a surface may answer for: the load token that issued its access
/// and the question the workspace asked when the surface materialized.
pub(crate) struct Authorized<A> {
    token: u64,
    ask: A,
}

impl<A: Ask> Authorized<A> {
    /// Takes the request as one snapshot of the bridge held it.
    pub(crate) fn new(token: u64, ask: A) -> Self {
        Self { token, ask }
    }

    /// The generation the answer must echo.
    pub(crate) fn generation(&self) -> u64 {
        self.ask.generation()
    }

    /// Calls the plugin's function once with this request and maps its answer.
    pub(crate) fn invoke<V>(
        &self,
        compute: &ComponentDataCallback,
        window: &mut Window,
        cx: &mut App,
        contract: u32,
        validate: impl FnOnce(&ComponentDataValue, &A) -> Result<V, Rejected>,
    ) -> Answer<V> {
        let arguments = [
            ComponentCallbackArgument::Number(self.ask.generation() as f64),
            ComponentCallbackArgument::Number(f64::from(contract)),
            ComponentCallbackArgument::String(self.ask.document()),
        ];
        match compute.snapshot_with(&arguments, window, cx) {
            Ok(ComponentDataValue::Null) => Answer::Working,
            Ok(value) => match validate(&value, &self.ask) {
                Ok(answer) => Answer::Answered(answer),
                Err(Rejected::Stale) => Answer::Stale,
                Err(Rejected::Refused(why)) => Answer::Refused(why),
            },
            Err(error) => Answer::Failed(crate::failure::message_of(&error)),
        }
    }

    /// Settles the plugin's answer into `family`, and says whether the family
    /// changed. A request that another question or another load has since
    /// replaced changes nothing, however the plugin answered it.
    pub(crate) fn settle<V, F: Settles<V> + Refuses>(
        &self,
        family: &mut F,
        verdict: Verdict<V>,
    ) -> Wake {
        if family.is_settled() {
            return Wake::None;
        }
        match verdict {
            Verdict::Working => Wake::None,
            Verdict::Keep(answer) => {
                if family.store(self.token, self.generation(), answer) {
                    Wake::Owner
                } else {
                    Wake::None
                }
            }
            Verdict::Reject(message) => {
                if family.fail(self.token, self.generation(), message) {
                    Wake::Owner
                } else {
                    Wake::None
                }
            }
            Verdict::Drop => {
                family.note_dropped();
                Wake::None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use proofread_review::{
        ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, Snapshot, SnapshotId,
    };

    use super::*;
    use crate::filter::{FILTER_RESULT_SCHEMA, FilterState, validate_answer};
    use gpui_shell::ComponentDataValue;

    fn subject(paths: &[&str]) -> crate::filter::FilterSubject {
        let side = |path: &str| FileSide::present(path, Content::text("a\n"));
        let files = paths
            .iter()
            .map(|path| ChangedFile::new(FileId::new(*path), side(path), side(path)))
            .collect::<Vec<_>>();
        let comparison = Comparison::new(
            ComparisonId::new("test/comparison"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            files,
        );
        crate::filter::FilterSubject::of_comparison(&comparison).expect("two small text files")
    }

    fn answer(generation: u64, keep: &[&str]) -> ComponentDataValue {
        let string = |text: &str| ComponentDataValue::String(text.into());
        ComponentDataValue::Object(vec![
            ("schema".into(), string(FILTER_RESULT_SCHEMA)),
            (
                "request".into(),
                ComponentDataValue::Number(generation as f64),
            ),
            (
                "keep".into(),
                ComponentDataValue::Array(keep.iter().map(|id| string(id)).collect()),
            ),
        ])
    }

    /// A loaded filter with one request asked, as a materialized surface would
    /// have snapshotted it.
    fn asked(paths: &[&str]) -> (FilterFamily, Authorized<FilterAsk>) {
        let mut family = FilterFamily::default();
        family
            .register("plug", 7, "tests-only", "Tests only")
            .expect("a filter is declared");
        family
            .ask("plug/tests-only", subject(paths))
            .expect("the filter is asked");
        let ask = family.current().expect("one request").clone();
        (family, Authorized::new(7, ask))
    }

    fn keeps(family: &FilterFamily) -> Option<Vec<String>> {
        match family.state() {
            FilterState::Ready { keep, .. } => Some(keep),
            _ => None,
        }
    }

    const BASE: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
    const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";

    fn action_subject(text: &str) -> crate::action::ActionSubject {
        use proofread_comparison::{PinnedRevision, Side};
        use proofread_review::{
            HandoffComparison, HandoffFinding, HandoffPlace, HandoffRepository, HandoffRevisions,
            HandoffSnippet, HandoffStanding,
        };
        crate::action::ActionSubject::new(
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
                    line: 2,
                    snippet: HandoffSnippet {
                        first_line: 1,
                        lines: vec!["a".into(), "b".into(), "c".into()],
                        focus: 1,
                    },
                },
                standing: HandoffStanding::AsWritten,
                written_against: None,
            },
            None,
            false,
        )
    }

    fn action_family() -> ActionFamily {
        let mut family = ActionFamily::default();
        family
            .register("plug", 7, "mark-as-nit", "Mark as nit")
            .expect("an action is declared");
        family
    }

    /// A loaded action with one invocation made, as a materialized surface
    /// would have snapshotted it.
    fn invoked(family: &mut ActionFamily, invocation: u64) -> Authorized<ActionAsk> {
        family
            .invoke(
                "plug/mark-as-nit",
                invocation,
                action_subject("one finding"),
            )
            .expect("the action is invoked");
        let ask = family.current().expect("one request").clone();
        Authorized::new(7, ask)
    }

    fn action_answer(generation: u64, effect: &str, text: &str) -> ComponentDataValue {
        let string = |text: &str| ComponentDataValue::String(text.into());
        ComponentDataValue::Object(vec![
            ("schema".into(), string(crate::action::ACTION_RESULT_SCHEMA)),
            (
                "request".into(),
                ComponentDataValue::Number(generation as f64),
            ),
            ("effect".into(), string(effect)),
            ("text".into(), string(text)),
        ])
    }

    /// An answer shaped for the other family, echoing this request's generation.
    fn filter_shaped(generation: u64) -> ComponentDataValue {
        let string = |text: &str| ComponentDataValue::String(text.into());
        ComponentDataValue::Object(vec![
            ("schema".into(), string(FILTER_RESULT_SCHEMA)),
            (
                "request".into(),
                ComponentDataValue::Number(generation as f64),
            ),
            (
                "keep".into(),
                ComponentDataValue::Array(vec![string("a.rs")]),
            ),
        ])
    }

    fn action_shaped(generation: u64) -> ComponentDataValue {
        action_answer(generation, "copy-text", "notes")
    }

    #[test]
    fn a_current_answer_changes_the_family_and_wakes_the_owner_once() {
        let (mut family, request) = asked(&["a.rs", "tests/b.rs"]);
        let generation = request.generation();
        let keep = match validate_answer(
            &answer(generation, &["tests/b.rs"]),
            family.current().unwrap(),
        ) {
            Ok(keep) => keep,
            Err(_) => panic!("the request's answer keeps the contract"),
        };
        assert_eq!(
            request.settle(&mut family, Verdict::Keep(keep)),
            Wake::Owner,
            "the answer changed what the list shows"
        );
        assert_eq!(
            keeps(&family).as_deref(),
            Some(&["tests/b.rs".to_owned()][..])
        );

        assert_eq!(
            request.settle(&mut family, Verdict::Keep(vec!["a.rs".to_owned()])),
            Wake::None,
            "a repeated render of an answered request wakes nobody"
        );
        assert_eq!(
            keeps(&family).as_deref(),
            Some(&["tests/b.rs".to_owned()][..]),
            "and does not replace the answer"
        );
    }

    #[test]
    fn a_pending_answer_wakes_nobody() {
        let (mut family, request) = asked(&["a.rs"]);
        assert_eq!(
            request.settle(&mut family, Verdict::Working),
            Wake::None,
            "a plugin still working asks for no frame, so it cannot loop"
        );
        assert!(
            matches!(family.state(), FilterState::Preparing { .. }),
            "the request is still being answered"
        );
    }

    #[test]
    fn an_answer_after_another_request_or_unload_changes_nothing_and_wakes_nobody() {
        // Another question replaced the one this surface snapshotted.
        let (mut family, request) = asked(&["a.rs"]);
        family
            .ask("plug/tests-only", subject(&["a.rs", "b.rs"]))
            .expect("the comparison moved on");
        assert_eq!(
            request.settle(&mut family, Verdict::Keep(vec!["a.rs".to_owned()])),
            Wake::None,
            "the answer belongs to a request that is no longer current"
        );
        assert!(
            matches!(family.state(), FilterState::Preparing { .. }),
            "the newer request was not answered by it"
        );

        // Another load replaced the plugin this surface answers for.
        let (mut family, request) = asked(&["a.rs"]);
        family.unload("plug");
        assert_eq!(
            request.settle(&mut family, Verdict::Keep(vec!["a.rs".to_owned()])),
            Wake::None
        );
        assert_eq!(
            request.settle(&mut family, Verdict::Reject("refused".to_owned())),
            Wake::None,
            "a refusal for an unloaded request is not stored either"
        );
        assert_eq!(family.state(), FilterState::Idle);
        assert_eq!(keeps(&family), None);
    }

    #[test]
    fn a_refusal_is_settled_once_and_an_older_answer_is_only_counted() {
        // An answer naming a file the request did not carry is refused once.
        let (mut family, request) = asked(&["a.rs", "tests/b.rs"]);
        let generation = request.generation();
        let refused = match validate_answer(
            &answer(generation, &["no/such/file"]),
            family.current().unwrap(),
        ) {
            Err(crate::filter::Refusal::Refused(why)) => why,
            _ => panic!("an unknown file id breaks the contract"),
        };
        assert_eq!(
            request.settle(&mut family, Verdict::Reject(refused.clone())),
            Wake::Owner,
            "the workspace is told why every file is listed"
        );
        assert!(
            matches!(family.state(), FilterState::Failed { message, .. } if message == refused),
            "the refusal is the answer to the current request"
        );
        assert_eq!(keeps(&family), None, "nothing is kept");
        assert_eq!(
            request.settle(&mut family, Verdict::Reject("again".to_owned())),
            Wake::None,
            "the refusal is settled once"
        );

        // An answer for an older request is counted and dropped.
        let (mut family, request) = asked(&["a.rs"]);
        family
            .ask("plug/tests-only", subject(&["a.rs", "tests/b.rs"]))
            .expect("a later request");
        assert_eq!(request.settle(&mut family, Verdict::Drop), Wake::None);
        assert_eq!(family.dropped(), 1);
        assert!(matches!(family.state(), FilterState::Preparing { .. }));
    }

    #[test]
    fn each_family_decodes_its_own_answer_shape_and_refuses_the_other() {
        // A filter answer is not an action answer, even when it echoes the
        // action request's generation.
        let mut actions = action_family();
        let request = invoked(&mut actions, 1);
        let generation = request.generation();
        match crate::action::validate_answer(&filter_shaped(generation), actions.current().unwrap())
        {
            Err(crate::action::Refusal::Refused(why)) => assert!(
                why.contains("keep") || why.contains(FILTER_RESULT_SCHEMA),
                "the refusal names what is wrong: {why}"
            ),
            _ => panic!("a filter answer is not an action answer"),
        }
        assert!(
            matches!(
                actions.state(),
                crate::action::ActionState::Preparing { invocation: 1, .. }
            ),
            "the refused answer left the invocation unanswered"
        );

        // An action answer is not a filter answer.
        let (filters, request) = asked(&["a.rs"]);
        let generation = request.generation();
        match validate_answer(&action_shaped(generation), filters.current().unwrap()) {
            Err(crate::filter::Refusal::Refused(why)) => assert!(
                why.contains("effect") || why.contains(crate::action::ACTION_RESULT_SCHEMA),
                "the refusal names what is wrong: {why}"
            ),
            _ => panic!("an action answer is not a filter answer"),
        }
        assert!(!filters.is_settled(), "nothing was answered");
        assert_eq!(keeps(&filters), None);
    }

    #[test]
    fn a_current_action_answer_changes_the_family_and_wakes_the_owner_once() {
        let mut family = action_family();
        let request = invoked(&mut family, 1);
        let generation = request.generation();
        let effect = match crate::action::validate_answer(
            &action_answer(generation, "suggest-text", "nit: one finding"),
            family.current().unwrap(),
        ) {
            Ok(effect) => effect,
            Err(_) => panic!("the request's answer keeps the contract"),
        };
        assert_eq!(
            request.settle(&mut family, Verdict::Keep(effect.clone())),
            Wake::Owner,
            "the answer changed what the action tells the workspace"
        );
        assert!(
            matches!(
                family.state(),
                crate::action::ActionState::Ready { effect: stored, .. } if stored == effect
            ),
            "the effect is stored for this invocation"
        );

        assert_eq!(
            request.settle(
                &mut family,
                Verdict::Keep(ActionEffect::CopyText("other".into()))
            ),
            Wake::None,
            "a repeated render of an answered invocation wakes nobody"
        );
        assert!(
            matches!(
                family.state(),
                crate::action::ActionState::Ready { effect: stored, .. } if stored == effect
            ),
            "and does not replace the answer"
        );
    }

    #[test]
    fn a_pending_action_answer_wakes_nobody() {
        let mut family = action_family();
        let request = invoked(&mut family, 1);
        assert_eq!(
            request.settle(&mut family, Verdict::Working),
            Wake::None,
            "a plugin still working asks for no frame, so it cannot loop"
        );
        assert!(
            matches!(
                family.state(),
                crate::action::ActionState::Preparing { invocation: 1, .. }
            ),
            "the invocation is still being answered"
        );
    }

    #[test]
    fn a_replaced_or_unloaded_action_changes_nothing_and_wakes_nobody() {
        // Another invocation replaced the one this surface snapshotted.
        let mut family = action_family();
        let request = invoked(&mut family, 1);
        let later = invoked(&mut family, 2);
        assert_eq!(
            request.settle(
                &mut family,
                Verdict::Keep(ActionEffect::CopyText("first".into()))
            ),
            Wake::None,
            "the answer belongs to an invocation that is no longer current"
        );
        assert!(
            matches!(
                family.state(),
                crate::action::ActionState::Preparing { invocation: 2, .. }
            ),
            "the newer invocation was not answered by it"
        );
        assert_eq!(
            later.settle(
                &mut family,
                Verdict::Keep(ActionEffect::CopyText("second".into()))
            ),
            Wake::Owner,
            "the current invocation's own answer still settles"
        );

        // Another load replaced the plugin this surface answers for.
        let mut family = action_family();
        let request = invoked(&mut family, 1);
        family.unload("plug");
        assert_eq!(
            request.settle(
                &mut family,
                Verdict::Keep(ActionEffect::CopyText("late".into()))
            ),
            Wake::None
        );
        assert_eq!(
            request.settle(&mut family, Verdict::Reject("refused".to_owned())),
            Wake::None,
            "a refusal for an unloaded action is not stored either"
        );
        assert_eq!(family.state(), crate::action::ActionState::Idle);
    }

    #[test]
    fn an_action_refusal_is_settled_once_and_an_older_answer_is_only_counted() {
        // An answer outside the closed effect set is refused once.
        let mut family = action_family();
        let request = invoked(&mut family, 1);
        let generation = request.generation();
        let refused = match crate::action::validate_answer(
            &action_answer(generation, "select-for-github", "x"),
            family.current().unwrap(),
        ) {
            Err(crate::action::Refusal::Refused(why)) => why,
            _ => panic!("an effect outside the set breaks the contract"),
        };
        assert_eq!(
            request.settle(&mut family, Verdict::Reject(refused.clone())),
            Wake::Owner,
            "the workspace is told why the action could not run"
        );
        assert!(
            matches!(
                family.state(),
                crate::action::ActionState::Failed { message, .. } if message == refused
            ),
            "the refusal is the answer to the current invocation"
        );
        assert_eq!(
            request.settle(&mut family, Verdict::Reject("again".to_owned())),
            Wake::None,
            "the refusal is settled once"
        );

        // An answer for an older invocation is counted and dropped.
        let mut family = action_family();
        let request = invoked(&mut family, 1);
        invoked(&mut family, 2);
        assert_eq!(request.settle(&mut family, Verdict::Drop), Wake::None);
        assert_eq!(family.dropped(), 1);
        assert!(matches!(
            family.state(),
            crate::action::ActionState::Preparing { invocation: 2, .. }
        ));
    }
}
