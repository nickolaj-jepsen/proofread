//! Invoking a plugin's finding action on one finding, and applying what it
//! answers.
//!
//! The card, the draft row and the chooser are the workspace's; a plugin only
//! answers one question about one finding with one inert effect from a closed
//! set. Applying that effect is the workspace's own act: a suggestion opens the
//! finding's own editor and changes nothing until the reviewer saves, and a copy
//! puts text on the clipboard. Nothing an action answers selects, sends,
//! exports, marks coverage, updates the review or creates or removes a finding.

use gpui_kit::base::h_flex;
use proofread_extensions::{ActionEffect, ActionState, ActionSubject};
use proofread_review::{FindingId, handoff_finding};

use super::*;
use crate::actions::{self, Now, Pending};
use crate::findings::ActionOffer;

impl Proofread {
    /// The actions loaded plugins offer on a finding, while a draft is open. A
    /// plugin that is not loaded (not approved, or disabled) offers none.
    pub(super) fn finding_action_offers(&self, cx: &App) -> Vec<ActionOffer> {
        if self.review.findings.draft().is_none() {
            return Vec::new();
        }
        self.extensions
            .read(cx)
            .finding_actions()
            .into_iter()
            .map(|action| ActionOffer {
                key: action.key(),
                title: action.title().to_owned(),
                provider: self.provider_name(action.plugin(), cx),
            })
            .collect()
    }

    /// Show the cards the actions that are on offer now.
    pub(super) fn sync_finding_actions(&mut self, cx: &mut Context<Self>) {
        let offers = self.finding_action_offers(cx);
        self.detail
            .update(cx, |detail, cx| detail.set_finding_actions(offers, cx));
    }

    /// Ask a plugin's action about one finding. Nothing changes until it
    /// answers, and then only by the effect the workspace applies.
    pub(super) fn run_finding_action(&mut self, id: &FindingId, key: &str, cx: &mut Context<Self>) {
        let Some(offer) = self
            .finding_action_offers(cx)
            .into_iter()
            .find(|offer| offer.key == key)
        else {
            self.review
                .findings
                .say("That action is not available: its plugin is not loaded.");
            cx.notify();
            return;
        };
        let Some(finding) = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.finding(id))
            .cloned()
        else {
            return;
        };
        let (Some(scope), Some(comparison)) = (
            self.review.findings.scope().cloned(),
            self.detail.read(cx).comparison().map(|c| c.id().clone()),
        ) else {
            return;
        };
        let (repository, revisions) = match self.handoff_subject(cx) {
            Ok(subject) => subject,
            Err(why) => {
                self.review.findings.say(why);
                cx.notify();
                return;
            }
        };
        self.review.action.next += 1;
        let pending = Pending {
            invocation: self.review.action.next,
            finding: id.clone(),
            text: finding.text().to_owned(),
            scope: scope.clone(),
            comparison: Some(comparison),
            key: key.to_owned(),
            title: offer.title.clone(),
            provider: offer.provider.clone(),
        };
        let subject = ActionSubject::new(
            repository,
            revisions,
            handoff_finding(&finding, &scope.base_revision, &scope.head_revision),
            finding
                .origin()
                .map(|origin| (origin.title().to_owned(), origin.run())),
            finding.edited_by_reviewer(),
        );
        let invocation = pending.invocation;
        self.review.findings.clear_notice();
        self.review.action.pending = Some(pending);
        let asked = self.extensions.update(cx, |host, cx| {
            host.invoke_finding_action(key, subject, invocation, cx)
        });
        if let Err(why) = asked {
            self.review.action.pending = None;
            self.review
                .findings
                .say(format!("The action could not be asked: {why}."));
        } else {
            self.review.findings.say(format!(
                "Asking {} (plugin {})…",
                offer.title, offer.provider
            ));
        }
        cx.notify();
    }

    /// Apply what the invoked action answered, or say why nothing was changed.
    pub(super) fn advance_finding_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_finding_actions(cx);
        let Some(pending) = self.review.action.pending.clone() else {
            return;
        };
        let (offered, state) = {
            let host = self.extensions.read(cx);
            (host.finding_actions(), host.finding_action_state())
        };
        if !offered.iter().any(|action| action.key() == pending.key) {
            self.finish_finding_action(actions::unloaded(&pending), cx);
            return;
        }
        let (effect, failure) = match state {
            ActionState::Ready {
                invocation, effect, ..
            } if invocation == pending.invocation => (Some(effect), None),
            ActionState::Failed {
                invocation,
                message,
                ..
            } if invocation == pending.invocation => (None, Some(message)),
            _ => return,
        };
        if let Some(message) = failure {
            self.finish_finding_action(actions::failed(&pending, &message), cx);
            return;
        }
        let Some(effect) = effect else {
            return;
        };
        let scope = self.review.findings.scope().cloned();
        let comparison = self.detail.read(cx).comparison().map(|c| c.id().clone());
        let text = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.finding(&pending.finding))
            .map(|finding| finding.text().to_owned());
        let wanted = actions::still_wanted(
            &pending,
            &Now {
                scope: scope.as_ref().filter(|_| !self.findings_are_stale(cx)),
                comparison: comparison.as_ref(),
                finding_text: text.as_deref(),
            },
        );
        if let Err(why) = wanted {
            self.finish_finding_action(actions::dropped(&pending, why), cx);
            return;
        }
        match effect {
            ActionEffect::CopyText(text) => {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
                self.finish_finding_action(actions::copied(&pending), cx);
            }
            ActionEffect::SuggestText(text) => {
                if self.review.finding_editor.is_some() {
                    self.finish_finding_action(
                        actions::dropped(&pending, "a finding is already open in its editor"),
                        cx,
                    );
                    return;
                }
                let Some(finding) = self
                    .review
                    .findings
                    .draft()
                    .and_then(|draft| draft.finding(&pending.finding))
                    .cloned()
                else {
                    return;
                };
                let banner = actions::suggestion_banner(&pending);
                self.finish_finding_action(String::new(), cx);
                self.review.findings.clear_notice();
                self.open_finding_editor(
                    findings::EditorPurpose::Rewrite {
                        id: pending.finding.clone(),
                        place: crate::findings::place(&finding),
                        suggestion: Some(banner),
                    },
                    text,
                    window,
                    cx,
                );
            }
            _ => self.finish_finding_action(
                actions::dropped(&pending, "it is not an effect this version applies"),
                cx,
            ),
        }
    }

    /// End the invocation, and say how it ended when there are words for it.
    fn finish_finding_action(&mut self, words: String, cx: &mut Context<Self>) {
        self.review.action.pending = None;
        if !words.is_empty() {
            self.review.findings.say(words);
        }
        self.extensions
            .update(cx, |host, cx| host.release_finding_action(cx));
        cx.notify();
    }

    /// Open the chooser of finding actions: every action on every finding, each
    /// by name and provider.
    pub(super) fn open_finding_action_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.finding_action_offers(cx).is_empty() {
            self.review
                .findings
                .say("No loaded plugin provides a finding action. Plugins… lists what is loaded.");
            cx.notify();
            return;
        }
        if self
            .review
            .findings
            .draft()
            .is_none_or(|draft| draft.findings().is_empty())
        {
            self.review
                .findings
                .say("Write a private finding first: an action works on one finding.");
            cx.notify();
            return;
        }
        self.open_picker(PickerKind::FindingAction, window, cx);
    }

    /// The chooser's rows: each action on each finding.
    pub(super) fn finding_action_rows(&self, cx: &App) -> Vec<PickerRow> {
        let offers = self.finding_action_offers(cx);
        let Some(draft) = self.review.findings.draft() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for finding in draft.findings() {
            for offer in &offers {
                rows.push(PickerRow {
                    id: format!(
                        "proofread-finding-action-choice/{}/{}",
                        finding.id().as_str(),
                        offer.key
                    ),
                    label: format!(
                        "{} · on {}: {}",
                        actions::provided(&offer.title, &offer.provider),
                        crate::findings::place(finding),
                        crate::filters::short(finding.text(), 48)
                    ),
                    selected: false,
                    hint: None,
                    choice: PickerChoice::FindingAction {
                        finding: finding.id().clone(),
                        key: offer.key.clone(),
                    },
                });
            }
        }
        rows
    }

    /// The actions on one draft row: a button each, named with its provider.
    pub(super) fn draft_action_buttons(
        &self,
        finding: &FindingId,
        offers: &[ActionOffer],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if offers.is_empty() {
            return None;
        }
        let mut row = h_flex().flex_wrap().gap_1().items_center();
        for offer in offers {
            let (id, key) = (finding.clone(), offer.key.clone());
            row = row.child(
                Button::new(gpui_kit::ElementId::Name(
                    format!("proofread-draft-action/{}/{}", finding.as_str(), offer.key).into(),
                ))
                .xsmall()
                .ghost()
                .label(offer.title.clone())
                .accessibility_label(format!(
                    "{}: a finding action from {} (plugin), on this private finding",
                    offer.title, offer.provider
                ))
                .tooltip(actions::provided(&offer.title, &offer.provider))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.run_finding_action(&id, &key, cx);
                })),
            );
        }
        Some(row.into_any_element())
    }
}
