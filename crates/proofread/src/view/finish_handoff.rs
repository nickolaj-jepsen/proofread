//! Finish review: the agent handoff side of the panel.
//!
//! A handoff is a self-contained Markdown task. On this side of the panel the
//! reviewer ticks the findings that belong in it (a selection apart from the
//! GitHub one), says what outcome they want, and reads the document exactly as
//! it will leave: what Copy puts on the clipboard and what Save writes is the
//! text in the preview, byte for byte, because all three are the one document
//! the handoff format returned.
//!
//! Nothing here launches an agent, opens a terminal, or contacts a service, and
//! nothing records a claim that the handoff was received: after a copy or a save
//! the panel says only what happened. The findings, their ticks, the outcome and
//! the publication history are exactly as they were, so the reviewer may copy
//! again or hand the same findings to someone else.
//!
//! The document is prepared by a handoff format a plugin contributes (the
//! bundled Markdown formatter). The host asks it with the ticked findings and
//! the review's identity only. It is asked again when a tick, the outcome (after
//! a pause in typing, like the GitHub summary), the format or the review
//! changes, and an answer for a request that is no longer the one the panel
//! describes is never previewed, copied or saved.
//!
//! What survives a restart is what the draft keeps: the ticks the reviewer left
//! out and the requested outcome. The chosen format, the side of the panel and
//! what the last copy or save said do not.

use std::path::{Path, PathBuf};

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::{IndentInline, InputEvent, OutdentInline, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, Styled as _, Subscription, TestSupportExt as _, Window, div, rems,
};
use proofread_extensions::{HandoffDocument, HandoffFormat, HandoffState};
use proofread_review::{
    BranchComparisonMode, Destination, Finding, FindingId, HandoffComparison, HandoffRemote,
    HandoffRepository, HandoffRequest, HandoffRevisions, Inclusion,
};

use super::finish::{FinishDestination, FinishPanel, SUMMARY_PAUSE};
use super::*;
use crate::coverage::describe_time;

/// The handoff side's two text fields: the outcome the reviewer types and the
/// read-only preview of the document.
pub(super) struct HandoffPane {
    outcome: Entity<TextareaState>,
    preview: Entity<TextareaState>,
    _subscription: Subscription,
}

/// What the last Copy or Save said.
struct Note {
    text: String,
    alert: bool,
    /// The platform's own words for what went wrong, kept off the main line:
    /// shown smaller beneath it and as a tooltip.
    detail: Option<String>,
}

/// The review a handoff describes: its repository and its exact revisions.
type Subject = (HandoffRepository, HandoffRevisions);

/// What the workspace remembers about handing findings off.
#[derive(Default)]
pub(super) struct HandoffUi {
    /// The format the reviewer chose, when more than one is available.
    format: Option<String>,
    /// Whether a save is waiting on the platform's prompt or on the write.
    saving: bool,
    note: Option<Note>,
    /// What the review on screen is, as the document will say it, or why it
    /// cannot be said. Read when the side is shown and when the review moves.
    subject: Option<Result<Subject, String>>,
    /// The revisions `subject` was read at, so a moved review is noticed
    /// without reading the repository again.
    revisions: Option<HandoffRevisions>,
    /// The format and the request the host was last asked about. It is asked
    /// again only when what the reviewer has decided differs, so a failure is
    /// never retried in a loop.
    asked: Option<(String, HandoffRequest)>,
    /// The text the preview field holds now.
    previewed: String,
    /// Counts the changes of the outcome, so only the last one's pause counts.
    typing: u64,
    /// Whether the outcome changed in the last [`SUMMARY_PAUSE`].
    typing_pending: bool,
}

/// Why Copy and Save are not available, and how to say it.
struct Block {
    id: &'static str,
    words: String,
    alert: bool,
}

/// What the reviewer is told when the platform has no save prompt to show. The
/// platform's own error is kept as detail, not as the sentence.
fn prompt_unavailable(error: &str) -> Note {
    Note {
        text: "Saving needs your desktop's file chooser, and it could not be opened here. \
               Nothing was written. Copy handoff still works."
            .to_owned(),
        alert: true,
        detail: Some(error.to_owned()),
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{count} {many}"),
    }
}

/// Where the platform's save prompt starts: the reviewer's home directory, or
/// the temporary directory when there is none. The review's own repository is
/// never proposed, so a saved handoff does not appear as a change in it.
fn save_directory() -> PathBuf {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|path| path.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// Write `text` to `path` as UTF-8, atomically: a temporary file beside it is
/// written and flushed, then renamed over the destination, so a failure leaves
/// whatever was there untouched. The platform's save prompt has already asked
/// the reviewer about replacing an existing file; nothing here replaces one the
/// prompt did not offer.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "the path names no file")
    })?;
    let mut temporary = std::ffi::OsString::from(".");
    temporary.push(name);
    temporary.push(format!(".proofread-{}.tmp", std::process::id()));
    let temporary = parent.join(temporary);
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

impl Proofread {
    /// How many findings are in the handoff's selection.
    pub(super) fn selected_for_handoff(&self) -> usize {
        self.review.findings.selected(Destination::Handoff).len()
    }

    /// Leave a finding out of the handoff, or put it back, from the draft's own
    /// control. The panel's ticks do the same without the notice.
    pub(super) fn toggle_handoff_selection(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        let Some(state) = self.review.findings.inclusion(Destination::Handoff, id) else {
            return;
        };
        let leaving = state == Inclusion::In;
        let result = if leaving {
            self.review.findings.leave_out(Destination::Handoff, id)
        } else {
            self.review.findings.put_in(Destination::Handoff, id)
        };
        if result.is_ok() && self.review.findings.notice().is_none() {
            self.review.findings.say(if leaving {
                "Left out of the handoff.".to_owned()
            } else {
                format!(
                    "Back in the handoff. Nothing is sent or started; the {} selection is not \
                     changed.",
                    self.opened_provider_title(cx)
                )
            });
        }
        self.review.handoff.note = None;
        cx.notify();
    }

    /// A tick in the panel: leave the finding out of the handoff, or put it back.
    fn toggle_handoff_tick(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        let result = match self.review.findings.inclusion(Destination::Handoff, id) {
            Some(Inclusion::In) => self.review.findings.leave_out(Destination::Handoff, id),
            Some(Inclusion::LeftOut) => self.review.findings.put_in(Destination::Handoff, id),
            _ => return,
        };
        if result.is_ok() {
            self.review.handoff.note = None;
        }
        cx.notify();
    }

    /// The revisions of the review on screen, as a handoff states them, or why
    /// they cannot be stated yet.
    fn handoff_revisions(&self, cx: &App) -> Result<HandoffRevisions, String> {
        if let Some(branch) = &self.review.branch {
            let Some(ready) = branch.ready_comparison() else {
                return Err("The comparison is still being read.".to_owned());
            };
            let comparison = match ready.mode() {
                BranchComparisonMode::MergeBase => HandoffComparison::MergeBaseToHead,
                BranchComparisonMode::TipToTip => HandoffComparison::TipToTip,
            };
            return Ok(HandoffRevisions {
                comparison,
                base: ready.base().clone(),
                head: ready.head().clone(),
                merge_base: ready.merge_base().map(str::to_owned),
            });
        }
        if !matches!(&self.active, Some(ActiveSource::Forge { .. })) {
            return Err(
                "Private findings are written in a branch review or a pull request. \
                        Open one first."
                    .to_owned(),
            );
        }
        let host = self.extensions.read(cx);
        let Some(reviews) = host.forge_reviews() else {
            return Err("The pull request is not shown yet.".to_owned());
        };
        let Some(review) = reviews.reviews().first() else {
            return Err("The pull request is not shown yet.".to_owned());
        };
        let metadata = review.metadata();
        let revision = |role: &str| {
            metadata
                .revisions()
                .iter()
                .find(|revision| revision.role().eq_ignore_ascii_case(role))
                .map(|revision| revision.revision().clone())
        };
        let (Some(base), Some(head)) = (revision("Base"), revision("Head")) else {
            return Err("The pull request does not name its revisions.".to_owned());
        };
        Ok(HandoffRevisions {
            comparison: HandoffComparison::MergeBaseToHead,
            base,
            head,
            merge_base: revision("Merge base").map(|revision| revision.id().to_owned()),
        })
    }

    /// Which repository the review on screen is, in terms a recipient can use.
    fn handoff_repository(&self, cx: &App) -> Result<HandoffRepository, String> {
        if self.review.branch.is_some() {
            let Some(summary) = self.local.read(cx).summary() else {
                return Err("The repository is not open.".to_owned());
            };
            let remotes = proofread_git::read_remotes(summary.path())
                .into_iter()
                .map(|remote| HandoffRemote {
                    name: remote.name,
                    url: remote.url,
                })
                .collect();
            return Ok(HandoffRepository::Local {
                name: summary.repository_name(),
                remotes,
            });
        }
        let Some(ActiveSource::Forge { provider }) = &self.active else {
            return Err(
                "Private findings are written in a branch review or a pull request. \
                        Open one first."
                    .to_owned(),
            );
        };
        let host = self.extensions.read(cx);
        let Some(reviews) = host.forge_reviews() else {
            return Err("The pull request is not shown yet.".to_owned());
        };
        let Some(review) = reviews.reviews().first() else {
            return Err("The pull request is not shown yet.".to_owned());
        };
        let metadata = review.metadata();
        let forge = host
            .forge_providers()
            .into_iter()
            .find(|entry| entry.id() == provider)
            .map_or_else(|| provider.clone(), |entry| entry.title().to_owned());
        // The host namespaces a review's identity by its provider; the forge's
        // own `owner/repo#number` is what a recipient can use.
        let identity = metadata.id().as_str();
        let identity = identity
            .strip_prefix(&format!("forge/{provider}/review/"))
            .unwrap_or(identity);
        let (repository, number) = match identity.rsplit_once('#') {
            Some((repository, number)) => (repository.to_owned(), number.parse().ok()),
            None => (identity.to_owned(), None),
        };
        Ok(HandoffRepository::PullRequest {
            forge,
            repository,
            number,
            title: metadata.title().to_owned(),
            url: host.forge_opened_address().map(|(_, url)| url),
        })
    }

    /// The identity and revisions of the review on screen, as a handoff states
    /// them, or why it cannot be stated yet.
    pub(super) fn handoff_subject(&self, cx: &App) -> Result<Subject, String> {
        let revisions = self.handoff_revisions(cx)?;
        let repository = self.handoff_repository(cx)?;
        Ok((repository, revisions))
    }

    /// The format the handoff is asked of: the reviewer's choice when there is
    /// one, otherwise the first available.
    fn handoff_format(&self, cx: &App) -> Option<HandoffFormat> {
        let formats = self.extensions.read(cx).handoff_formats();
        self.review
            .handoff
            .format
            .as_ref()
            .and_then(|chosen| formats.iter().find(|format| format.id() == chosen))
            .or_else(|| formats.first())
            .cloned()
    }

    /// The request the panel describes now: the ticked findings, the outcome,
    /// and the review as it was last read.
    fn desired_handoff(&self) -> Result<HandoffRequest, String> {
        let Some(subject) = &self.review.handoff.subject else {
            return Err("The handoff is not prepared yet.".to_owned());
        };
        let (repository, revisions) = subject.clone()?;
        let (Some(draft), Some(scope)) =
            (self.review.findings.draft(), self.review.findings.scope())
        else {
            return Err("There is no draft to hand off.".to_owned());
        };
        HandoffRequest::of_draft(
            draft,
            repository,
            revisions,
            &scope.base_revision,
            &scope.head_revision,
        )
        .map_err(|problem| problem.message())
    }

    /// What the host should be asked for: the format and the request, when both
    /// can be had.
    fn wanted_handoff(&self, cx: &App) -> Option<(String, HandoffRequest)> {
        let request = self.desired_handoff().ok()?;
        let format = self.handoff_format(cx)?;
        Some((format.id().to_owned(), request))
    }

    /// The document that answers what the panel describes now, and only that:
    /// an answer for another selection, outcome or review is never returned.
    fn current_handoff(&self, cx: &App) -> Option<HandoffDocument> {
        let wanted = self.desired_handoff().ok()?;
        match self.extensions.read(cx).handoff_state() {
            HandoffState::Ready {
                request, document, ..
            } if *request == wanted => Some(document),
            _ => None,
        }
    }

    /// Whether the panel is open on the handoff side.
    fn handoff_side_open(&self) -> bool {
        self.review.submission.panel.is_some()
            && self.review.submission.destination == FinishDestination::Handoff
    }

    /// The two text fields of the side, with the outcome the draft keeps.
    pub(super) fn new_handoff_pane(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> HandoffPane {
        let outcome_text = self
            .review
            .findings
            .draft()
            .map(|draft| draft.summary(Destination::Handoff).to_owned())
            .unwrap_or_default();
        let outcome = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("What should be done about these findings? (optional)")
                .default_value(outcome_text)
        });
        let preview = cx.new(|cx| TextareaState::new(window, cx));
        let subscription = cx.subscribe_in(&outcome, window, |this, outcome, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let typed = outcome.read(cx).value().to_string();
                this.outcome_changed(&typed, cx);
            }
        });
        HandoffPane {
            outcome,
            preview,
            _subscription: subscription,
        }
    }

    /// Forget what the side asked and showed, so it asks afresh when it is
    /// shown again (which is how a failed format is retried).
    pub(super) fn reset_handoff(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.review.handoff;
        state.note = None;
        state.saving = false;
        state.subject = None;
        state.revisions = None;
        state.asked = None;
        state.previewed = String::new();
        state.typing_pending = false;
        self.extensions
            .update(cx, |host, cx| host.release_handoff(cx));
    }

    /// Say nothing about the last copy or save.
    pub(super) fn clear_handoff_note(&mut self) {
        self.review.handoff.note = None;
    }

    /// Let go of the document the host holds, when the side is left or the panel
    /// closes. The ticks and the outcome stay.
    pub(super) fn release_handoff_side(&mut self, cx: &mut Context<Self>) {
        self.review.handoff.asked = None;
        self.review.handoff.typing_pending = false;
        self.extensions
            .update(cx, |host, cx| host.release_handoff(cx));
    }

    /// The outcome changed: the document is prepared again once the reviewer
    /// pauses, and until then it is out of date.
    fn outcome_changed(&mut self, typed: &str, cx: &mut Context<Self>) {
        self.review.handoff.note = if self.review.findings.set_outcome(typed).is_err() {
            Some(Note {
                text: "This outcome is too long to keep.".to_owned(),
                alert: true,
                detail: None,
            })
        } else {
            None
        };
        let state = &mut self.review.handoff;
        state.typing = state.typing.wrapping_add(1);
        state.typing_pending = true;
        let generation = state.typing;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SUMMARY_PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                if this.review.handoff.typing == generation {
                    this.review.handoff.typing_pending = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether the side shows something other than what the reviewer has
    /// decided since it last asked: the draw then asks.
    pub(super) fn handoff_is_stale(&self, cx: &App) -> bool {
        if !self.handoff_side_open() || self.review.handoff.typing_pending {
            return false;
        }
        let state = &self.review.handoff;
        let shown = self
            .current_handoff(cx)
            .map(|document| document.text().to_owned())
            .unwrap_or_default();
        state.subject.is_none()
            || state.revisions != self.handoff_revisions(cx).ok()
            || state.asked != self.wanted_handoff(cx)
            || state.previewed != shown
    }

    /// Make the format prepare what the panel describes now, and show it in the
    /// preview only once it is the answer to exactly that.
    pub(super) fn advance_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.handoff_side_open() || self.review.handoff.typing_pending {
            return;
        }
        self.review.handoff.revisions = self.handoff_revisions(cx).ok();
        self.review.handoff.subject = Some(self.handoff_subject(cx));
        let wanted = self.wanted_handoff(cx);
        if self.review.handoff.asked != wanted {
            match &wanted {
                Some((format, request)) => {
                    let (format, request) = (format.clone(), request.clone());
                    self.extensions.update(cx, |host, cx| {
                        let _ = host.prepare_handoff(&format, request, cx);
                    });
                }
                None => self
                    .extensions
                    .update(cx, |host, cx| host.release_handoff(cx)),
            }
            self.review.handoff.asked = wanted;
        }
        let text = self
            .current_handoff(cx)
            .map(|document| document.text().to_owned())
            .unwrap_or_default();
        if self.review.handoff.previewed != text
            && let Some(preview) = self
                .review
                .submission
                .panel
                .as_ref()
                .map(|panel| panel.handoff.preview.clone())
        {
            let shown = text.clone();
            preview.update(cx, |state, cx| state.set_value(shown, window, cx));
            self.review.handoff.previewed = text;
        }
        window.refresh();
        cx.notify();
    }

    /// Open Finish review on the handoff side, or say why there is nothing to
    /// hand off.
    pub(super) fn open_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        if self.review.findings.draft().is_none() {
            self.review.findings.say(
                "Private findings are written in a branch review or a pull request. Open one \
                 first.",
            );
            cx.notify();
            return;
        }
        self.open_finish_panel_on(FinishDestination::Handoff, window, cx);
    }

    /// Put exactly the previewed text on the clipboard.
    fn copy_handoff(&mut self, cx: &mut Context<Self>) {
        if !self.handoff_side_open() {
            return;
        }
        let document = match (self.handoff_block(cx), self.current_handoff(cx)) {
            (None, Some(document)) => document,
            (block, _) => {
                self.review.handoff.note = Some(Note {
                    text: block.map_or_else(|| self.handoff_unprepared(cx), |block| block.words),
                    alert: true,
                    detail: None,
                });
                cx.notify();
                return;
            }
        };
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            document.text().to_owned(),
        ));
        self.review.handoff.note = Some(Note {
            text: "Copied to the clipboard.".to_owned(),
            alert: false,
            detail: None,
        });
        cx.notify();
    }

    /// Ask where to save exactly the previewed text, and write it there.
    fn save_handoff(&mut self, cx: &mut Context<Self>) {
        if !self.handoff_side_open() || self.review.handoff.saving {
            return;
        }
        let document = match (self.handoff_block(cx), self.current_handoff(cx)) {
            (None, Some(document)) => document,
            (block, _) => {
                self.review.handoff.note = Some(Note {
                    text: block.map_or_else(|| self.handoff_unprepared(cx), |block| block.words),
                    alert: true,
                    detail: None,
                });
                cx.notify();
                return;
            }
        };
        let text = document.text().to_owned();
        let prompt = cx.prompt_for_new_path(&save_directory(), Some(document.file_name()));
        self.review.handoff.saving = true;
        self.review.handoff.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let chosen = prompt.await;
            let outcome = match chosen {
                Ok(Ok(Some(path))) => {
                    let target = path.clone();
                    let written = cx
                        .background_spawn(async move { write_atomic(&target, &text) })
                        .await;
                    Some(match written {
                        Ok(()) => Note {
                            text: format!("Saved to {}.", path.display()),
                            alert: false,
                            detail: None,
                        },
                        Err(error) => Note {
                            text: format!(
                                "Could not save to {}: {error}. Nothing was written.",
                                path.display()
                            ),
                            alert: true,
                            detail: None,
                        },
                    })
                }
                Ok(Err(error)) => Some(prompt_unavailable(&error.to_string())),
                // Cancelled, or the prompt went away: nothing happened.
                Ok(Ok(None)) | Err(_) => Some(Note {
                    text: "Save cancelled. Nothing was written.".to_owned(),
                    alert: false,
                    detail: None,
                }),
            };
            this.update(cx, |this, cx| {
                this.review.handoff.saving = false;
                this.review.handoff.note = outcome;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The words for a handoff that is not there although nothing says why.
    fn handoff_unprepared(&self, _cx: &App) -> String {
        "The handoff is still being prepared.".to_owned()
    }

    /// Why Copy and Save are not available now, or `None` when they are.
    fn handoff_block(&self, cx: &App) -> Option<Block> {
        let host = self.extensions.read(cx);
        if host.handoff_formats().is_empty() {
            return Some(Block {
                id: "proofread-finish-handoff-blocked",
                words: "No handoff format is available: the plugin that provides one is turned \
                        off or failed to load. Your draft and selection are untouched."
                    .to_owned(),
                alert: true,
            });
        }
        let blocked = |words: String| Block {
            id: "proofread-finish-handoff-blocked",
            words,
            alert: false,
        };
        if let Err(why) = self.desired_handoff() {
            return Some(blocked(if self.selected_for_handoff() == 0 {
                "Nothing is ticked, so there is nothing to copy or save. Tick a finding.".to_owned()
            } else {
                why
            }));
        }
        if self.writing_is_open() {
            return Some(blocked(
                "A finding or a reply is still open in its editor. Save it (Ctrl+Enter) or \
                 cancel it first; nothing is lost either way."
                    .to_owned(),
            ));
        }
        if self.review.handoff.typing_pending {
            return Some(blocked(
                "The text is prepared again when you stop typing.".to_owned(),
            ));
        }
        if self.current_handoff(cx).is_none() {
            return Some(match host.handoff_state() {
                HandoffState::Failed { message, .. } => Block {
                    id: "proofread-finish-handoff-failed",
                    words: format!("{message} Your draft, ticks and outcome are untouched."),
                    alert: true,
                },
                _ => Block {
                    id: "proofread-finish-handoff-preparing",
                    words: "Preparing the handoff…".to_owned(),
                    alert: false,
                },
            });
        }
        if self.review.handoff.saving {
            return Some(blocked("Waiting for the save prompt.".to_owned()));
        }
        None
    }

    /// Choose the next available format. Only offered when there are several.
    fn next_handoff_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let formats = self.extensions.read(cx).handoff_formats();
        if formats.len() < 2 {
            return;
        }
        let current = self.handoff_format(cx).map(|format| format.id().to_owned());
        let at = formats
            .iter()
            .position(|format| Some(format.id()) == current.as_deref())
            .unwrap_or(0);
        self.review.handoff.format = Some(formats[(at + 1) % formats.len()].id().to_owned());
        self.review.handoff.note = None;
        self.advance_handoff(window, cx);
    }

    /// The handoff's side of the panel: its body, top to bottom, and its foot.
    pub(super) fn finish_handoff(
        &self,
        panel: &FinishPanel,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let theme = cx.theme().clone();
        let host = self.extensions.read(cx);
        let formats = host.handoff_formats();
        let format = self.handoff_format(cx);
        let draft_findings: Vec<Finding> = self
            .review
            .findings
            .draft()
            .map(|draft| draft.findings().to_vec())
            .unwrap_or_default();
        let selected = self.selected_for_handoff();
        let state = &self.review.handoff;
        let line = |id: &'static str, text: String| {
            div()
                .id(id)
                .role(Role::Label)
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_sm()
                .child(text)
        };
        let alert = |id: &'static str, text: String, danger: bool| {
            div()
                .id(id)
                .role(if danger { Role::Alert } else { Role::Status })
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_xs()
                .text_color(if danger {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .child(text)
        };
        let mut body: Vec<AnyElement> = Vec::new();

        // The format, which is a plugin's, inspectable but not required reading.
        let format_words = match &format {
            Some(format) => format!(
                "Format: {} ({}, from the plugin {})",
                format.title(),
                format.media_type(),
                format.plugin()
            ),
            None => "No handoff format is available: the plugin that provides one is turned off \
                     or failed to load. Your draft and selection are untouched."
                .to_owned(),
        };
        body.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    line("proofread-finish-handoff-format", format_words)
                        .flex_1()
                        .text_xs()
                        .text_color(if format.is_some() {
                            theme.muted_foreground
                        } else {
                            theme.danger
                        }),
                )
                .when(formats.len() > 1, |row| {
                    row.child(
                        Button::new("proofread-finish-handoff-change-format")
                            .xsmall()
                            .ghost()
                            .label("Change format")
                            .accessibility_label("Use the next handoff format")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.next_handoff_format(window, cx)
                            })),
                    )
                })
                .into_any_element(),
        );

        // The review it describes: exactly the revisions being read.
        if let Some(Ok((repository, revisions))) = &state.subject {
            let what = match repository {
                HandoffRepository::PullRequest {
                    repository, number, ..
                } => match number {
                    Some(number) => format!("{repository} pull request #{number}"),
                    None => repository.clone(),
                },
                HandoffRepository::Local { name, .. } => format!("the local repository {name}"),
            };
            body.push(
                line(
                    "proofread-finish-handoff-revisions",
                    format!(
                        "Describes {what} as read at head {} (base {}). It names these \
                         revisions exactly, whatever the branch is now.",
                        revisions.head.id(),
                        revisions.base.id()
                    ),
                )
                .text_xs()
                .text_color(theme.muted_foreground)
                .into_any_element(),
            );
        }
        if let Some(behind) = self.review.revisions.behind() {
            body.push(
                alert(
                    "proofread-finish-handoff-newer",
                    format!(
                        "A newer revision was announced: {} The handoff still describes the \
                         revisions being read; update the review first to hand off the newer \
                         ones.",
                        behind.text(&self.opened_provider_title(cx))
                    ),
                    false,
                )
                .into_any_element(),
            );
        }

        // The requested outcome, kept with the draft. A handoff has no use for
        // a tab character either, so Tab leaves the field.
        body.push(
            div()
                .text_sm()
                .font_medium()
                .child("Requested outcome (optional)")
                .into_any_element(),
        );
        body.push(
            div()
                .capture_action(|_: &IndentInline, window, cx| {
                    window.focus_next(cx);
                    cx.stop_propagation();
                })
                .capture_action(|_: &OutdentInline, window, cx| {
                    window.focus_prev(cx);
                    cx.stop_propagation();
                })
                .child(
                    Textarea::new(&panel.handoff.outcome)
                        .accessibility_id("proofread-finish-handoff-outcome")
                        .aria_label("Requested outcome of the handoff")
                        .h(rems(5.)),
                )
                .into_any_element(),
        );

        // The findings, in full, with a tick each.
        let count_words = if draft_findings.is_empty() {
            "There are no findings to hand off. Write one on a line, a file or the whole \
             comparison."
                .to_owned()
        } else if selected == 0 {
            "No findings are ticked for the handoff. Copy and Save are not available until one \
             is."
            .to_owned()
        } else {
            format!(
                "{} selected for the handoff",
                plural(selected, "finding", "findings")
            )
        };
        body.push(
            line("proofread-finish-handoff-selected", count_words)
                .font_medium()
                .into_any_element(),
        );
        for finding in &draft_findings {
            body.push(self.handoff_row(finding, cx));
        }

        // The preview: the document as raw text, which is what is copied and
        // saved.
        let document = self.current_handoff(cx);
        let preview_label = match &document {
            Some(document) => format!(
                "Preview of {}: this is the exact text that Copy handoff and Save handoff… use.",
                document.file_name()
            ),
            None => "Preview: nothing to show yet.".to_owned(),
        };
        body.push(
            div()
                .id("proofread-finish-handoff-preview-label")
                .role(Role::Label)
                .test_support()
                .aria_label(preview_label.clone())
                .text_sm()
                .font_medium()
                .child(preview_label)
                .into_any_element(),
        );
        body.push(
            Textarea::new(&panel.handoff.preview)
                .readonly(true)
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .accessibility_id("proofread-finish-handoff-preview")
                .aria_label("Handoff preview")
                .h(rems(14.))
                .into_any_element(),
        );
        body.push(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    "Copying or saving sends nothing, starts no agent and records no delivery: \
                     you choose the recipient and how it gets there. Your private findings and \
                     both selections stay exactly as they are.",
                )
                .into_any_element(),
        );

        // The foot: why nothing can be copied yet, or what the last attempt
        // said, and the buttons.
        let block = self.handoff_block(cx);
        let ready = block.is_none();
        let mut foot = div().flex().flex_col().gap_2().min_w_0();
        if let Some(block) = &block {
            foot = foot.child(alert(block.id, block.words.clone(), block.alert));
        }
        if let Some(note) = &state.note {
            foot = foot.child(alert(
                "proofread-finish-handoff-note",
                note.text.clone(),
                note.alert,
            ));
            if let Some(detail) = &note.detail {
                foot = foot.child(
                    div()
                        .id("proofread-finish-handoff-note-detail")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(format!("Detail: {detail}"))
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("Detail: {detail}")),
                );
            }
        }
        let foot = foot
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1())
                    .child(
                        Button::new("proofread-finish-cancel")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .accessibility_label(
                                "Close and keep the ticks and the requested outcome",
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.close_submission(window, cx)
                            })),
                    )
                    .child(
                        Button::new("proofread-finish-handoff-save")
                            .small()
                            .outline()
                            .label("Save handoff…")
                            .disabled(!ready)
                            .accessibility_label(if ready {
                                "Save handoff: choose where to save the previewed text"
                            } else {
                                "Save handoff, not available yet; the reason is shown above"
                            })
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.save_handoff(cx)),
                            ),
                    )
                    .child(
                        Button::new("proofread-finish-handoff-copy")
                            .small()
                            .primary()
                            .label("Copy handoff")
                            .disabled(!ready)
                            .accessibility_label(if ready {
                                "Copy handoff: put the previewed text on the clipboard"
                            } else {
                                "Copy handoff, not available yet; the reason is shown above"
                            })
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.copy_handoff(cx)),
                            ),
                    ),
            )
            .into_any_element();
        (body, foot)
    }

    /// One finding: its tick, its place and its words in full, and anything the
    /// reviewer should know before ticking it for a handoff.
    fn handoff_row(&self, finding: &Finding, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id: FindingId = finding.id().clone();
        let ticked = self
            .review
            .findings
            .inclusion(Destination::Handoff, &id)
            .is_some_and(|state| state == Inclusion::In);
        let place = crate::findings::place(finding);
        let provider = self.opened_provider_title(cx);
        // A handoff records no delivery, so a finding the forge has is as good
        // as any; a line that was not found is quoted as it was written.
        let mut notes = Vec::new();
        if let Some((record, _)) = self.review.findings.standing(&id).sent.last() {
            notes.push(format!(
                "Already on {provider}, sent {}. A handoff is separate: tick it as you like.",
                describe_time(record.at())
            ));
        }
        if finding.is_unmatched() {
            notes.push(
                "Its line was not found in the updated review, so it cannot go to GitHub; the \
                 handoff quotes it as it was written."
                    .to_owned(),
            );
        }
        let name = if notes.is_empty() {
            format!("{place}: {}", finding.text())
        } else {
            format!("{place}: {} · {}", finding.text(), notes.join(" "))
        };
        let tick_id = id.clone();
        div()
            .id(ElementId::Name(
                format!("proofread-finish-handoff-finding/{}", id.as_str()).into(),
            ))
            .role(Role::ListItem)
            .test_support()
            .aria_label(name)
            .flex()
            .items_start()
            .gap_2()
            .min_w_0()
            .child(
                Checkbox::new(ElementId::Name(
                    format!("proofread-finish-handoff-tick/{}", id.as_str()).into(),
                ))
                .accessibility_label(format!("Include in the handoff: {place}"))
                .checked(ticked)
                .on_click(
                    cx.listener(move |this, _: &bool, _, cx| {
                        this.toggle_handoff_tick(&tick_id, cx)
                    }),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(place),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_normal()
                            .text_sm()
                            .child(finding.text().to_owned()),
                    )
                    .children(notes.into_iter().map(|note| {
                        div()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(note)
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing save prompt is one plain sentence that says what still works;
    /// the platform's raw error is detail, never the main line.
    #[test]
    fn a_missing_save_prompt_is_said_plainly_with_the_raw_error_as_detail() {
        let raw = "ZBus Error: org.freedesktop.DBus.Error.ServiceUnknown";
        let note = prompt_unavailable(raw);
        assert!(note.alert);
        assert!(
            note.text.contains("file chooser") && note.text.contains("Copy handoff still works")
        );
        assert!(!note.text.contains("ZBus"), "{}", note.text);
        assert_eq!(note.detail.as_deref(), Some(raw));
    }
}
