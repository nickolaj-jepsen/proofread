//! Handing selected findings to an agent: choose, preview, copy or save.
//!
//! A handoff is a self-contained Markdown task. The reviewer chooses which
//! findings belong in it (a selection apart from the GitHub one), says what
//! outcome they want, and reads the document exactly as it will leave: what
//! Copy puts on the clipboard and what Save writes is the text in the preview,
//! byte for byte, because all three are the one document the handoff format
//! returned.
//!
//! Nothing here launches an agent, opens a terminal, or contacts a service, and
//! nothing records a claim that the handoff was received: after a copy or a save
//! the dialog says only what happened. The findings, their selections, the
//! outcome and the publication history are exactly as they were, so the reviewer
//! may copy again or hand the same findings to someone else.
//!
//! The document is prepared by a handoff format a plugin contributes (the
//! bundled Markdown formatter). The host asks it with the selected findings and
//! the review's identity only; an answer for a request that is no longer the
//! one the dialog shows is never previewed, copied or saved.

use std::path::{Path, PathBuf};

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dialog::Dialog,
    input::{InputEvent, Textarea, TextareaState},
};
use gpui_kit::{
    App, ClickEvent, ElementId, Entity, Focusable as _, InteractiveElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window, div, rems,
};
use proofread_extensions::{HandoffDocument, HandoffFormat, HandoffState};
use proofread_review::{
    BranchComparisonMode, Destination, FindingId, HandoffComparison, HandoffRemote,
    HandoffRepository, HandoffRequest, HandoffRevisions,
};

use super::*;
use crate::findings::ReviewScope;

/// The dialog: the outcome field, the read-only preview, and the review the
/// handoff describes, all as they were when it opened.
pub(super) struct HandoffDialog {
    outcome: Entity<TextareaState>,
    preview: Entity<TextareaState>,
    /// The review the dialog was opened for. A handoff describes exactly these
    /// revisions; if the review on screen moves, the dialog says so and offers
    /// nothing until it is opened again.
    scope: ReviewScope,
    repository: HandoffRepository,
    revisions: HandoffRevisions,
    /// The text the preview field holds now.
    previewed: String,
    _subscriptions: Vec<Subscription>,
}

/// What the last Copy or Save said.
struct Note {
    text: String,
    alert: bool,
    /// The platform's own words for what went wrong, kept off the main line:
    /// shown smaller beneath it and as a tooltip.
    detail: Option<String>,
}

/// What the workspace remembers about handing findings off.
#[derive(Default)]
pub(super) struct HandoffUi {
    pub(super) dialog: Option<HandoffDialog>,
    /// The format the reviewer chose, when more than one is available.
    format: Option<String>,
    /// Whether a save is waiting on the platform's prompt or on the write.
    saving: bool,
    note: Option<Note>,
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
    /// How many findings are selected for the handoff.
    pub(super) fn selected_for_handoff(&self) -> usize {
        self.review
            .findings
            .draft()
            .map_or(0, |draft| draft.selected(Destination::Handoff).len())
    }

    /// Choose or release a finding for the handoff.
    pub(super) fn toggle_handoff_selection(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        let Some(draft) = self.review.findings.draft() else {
            return;
        };
        let chosen = !draft.is_selected(Destination::Handoff, id);
        if self.review.findings.select_for_handoff(id, chosen).is_ok()
            && self.review.findings.notice().is_none()
        {
            self.review.findings.say(if chosen {
                format!(
                    "Selected for the handoff. Nothing is sent or started; the {} selection is \
                     not changed.",
                    self.opened_provider_title(cx)
                )
            } else {
                "No longer selected for the handoff.".to_owned()
            });
        }
        cx.notify();
    }

    /// The identity and revisions of the review on screen, as a handoff states
    /// them, or why it cannot be stated yet.
    pub(super) fn handoff_subject(
        &self,
        cx: &App,
    ) -> Result<(HandoffRepository, HandoffRevisions), String> {
        if let Some(branch) = &self.review.branch {
            let Some(ready) = branch.ready_comparison() else {
                return Err(
                    "The comparison is still being read. Open the handoff once it is \
                            shown."
                        .to_owned(),
                );
            };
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
            let comparison = match ready.mode() {
                BranchComparisonMode::MergeBase => HandoffComparison::MergeBaseToHead,
                BranchComparisonMode::TipToTip => HandoffComparison::TipToTip,
            };
            return Ok((
                HandoffRepository::Local {
                    name: summary.repository_name(),
                    remotes,
                },
                HandoffRevisions {
                    comparison,
                    base: ready.base().clone(),
                    head: ready.head().clone(),
                    merge_base: ready.merge_base().map(str::to_owned),
                },
            ));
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
        Ok((
            HandoffRepository::PullRequest {
                forge,
                repository,
                number,
                title: metadata.title().to_owned(),
                url: host.forge_opened_address().map(|(_, url)| url),
            },
            HandoffRevisions {
                comparison: HandoffComparison::MergeBaseToHead,
                base,
                head,
                merge_base: revision("Merge base").map(|revision| revision.id().to_owned()),
            },
        ))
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

    /// The request the dialog describes now: the selected findings, the
    /// outcome, and the review as it was when the dialog opened.
    fn desired_handoff(&self) -> Result<HandoffRequest, String> {
        let Some(open) = &self.review.handoff.dialog else {
            return Err("The handoff is not open.".to_owned());
        };
        let (Some(draft), Some(scope)) =
            (self.review.findings.draft(), self.review.findings.scope())
        else {
            return Err("There is no draft to hand off.".to_owned());
        };
        if scope != &open.scope {
            return Err(
                "The review on screen is not the one this handoff was opened for. \
                        Close it and open the handoff again."
                    .to_owned(),
            );
        }
        HandoffRequest::of_draft(
            draft,
            open.repository.clone(),
            open.revisions.clone(),
            &scope.base_revision,
            &scope.head_revision,
        )
        .map_err(|problem| problem.message())
    }

    /// The document that answers what the dialog describes now, and only that:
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

    /// Open the handoff dialog, or say why there is nothing to hand off.
    pub(super) fn open_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        let say = |this: &mut Self, words: &str, cx: &mut Context<Self>| {
            this.review.findings.say(words);
            cx.notify();
        };
        if self.review.findings.draft().is_none() {
            return say(
                self,
                "Private findings are written in a branch review or a pull request. Open one \
                 first.",
                cx,
            );
        }
        if self.review.handoff.dialog.is_some() {
            return;
        }
        let (repository, revisions) = match self.handoff_subject(cx) {
            Ok(subject) => subject,
            Err(why) => return say(self, &why, cx),
        };
        if self.review.finding_editor.is_some() || self.discussion_editor_open() {
            return say(
                self,
                "A finding or a reply is still open in its editor. Save it (Ctrl+Enter) or \
                 cancel it first; nothing is lost either way.",
                cx,
            );
        }
        let Some(scope) = self.review.findings.scope().cloned() else {
            return;
        };
        // One dialog at a time, with what each held kept.
        if self.review.submission.dialog.is_some() {
            self.close_submission(window, cx);
        }
        self.review.findings.clear_notice();
        self.review.handoff.note = None;
        self.review.handoff.saving = false;
        // Opening again asks afresh, which is how a failed format is retried.
        self.extensions
            .update(cx, |host, cx| host.release_handoff(cx));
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
        let on_outcome =
            cx.subscribe_in(
                &outcome,
                window,
                |this, outcome, event, window, cx| match event {
                    // Ctrl+Enter copies; plain Enter is a new line.
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => this.copy_handoff(cx),
                    InputEvent::Change => {
                        let typed = outcome.read(cx).value().to_string();
                        if this.review.findings.set_outcome(&typed).is_err() {
                            this.review.handoff.note = Some(Note {
                                text: "This outcome is too long to keep.".to_owned(),
                                alert: true,
                                detail: None,
                            });
                        } else {
                            this.review.handoff.note = None;
                        }
                        this.advance_handoff(window, cx);
                    }
                    _ => {}
                },
            );
        let on_preview = cx.subscribe_in(&preview, window, |this, _, event, _, cx| {
            if let InputEvent::PressEnter {
                secondary: true, ..
            } = event
            {
                this.copy_handoff(cx);
            }
        });
        let focus = outcome.read(cx).focus_handle(cx);
        self.review.handoff.dialog = Some(HandoffDialog {
            outcome,
            preview,
            scope,
            repository,
            revisions,
            previewed: String::new(),
            _subscriptions: vec![on_outcome, on_preview],
        });
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_handoff(view, dialog, cx))
        });
        focus.focus(window, cx);
        self.advance_handoff(window, cx);
        cx.notify();
    }

    /// Close the dialog. The selection and the outcome stay; nothing was sent.
    pub(super) fn close_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.handoff.dialog = None;
        window.close_dialog(cx);
        self.extensions
            .update(cx, |host, cx| host.release_handoff(cx));
        self.detail_focus.focus(window, cx);
        cx.notify();
    }

    /// Make the format prepare what the dialog describes now, and show it in
    /// the preview only once it is the answer to exactly that.
    pub(super) fn advance_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.handoff.dialog.is_none() {
            return;
        }
        match (self.desired_handoff(), self.handoff_format(cx)) {
            (Ok(request), Some(format)) => {
                let id = format.id().to_owned();
                self.extensions.update(cx, |host, cx| {
                    let _ = host.prepare_handoff(&id, request, cx);
                });
            }
            _ => self
                .extensions
                .update(cx, |host, cx| host.release_handoff(cx)),
        }
        let text = self
            .current_handoff(cx)
            .map(|document| document.text().to_owned())
            .unwrap_or_default();
        if let Some(open) = self.review.handoff.dialog.as_mut()
            && open.previewed != text
        {
            let shown = text.clone();
            open.preview
                .update(cx, |state, cx| state.set_value(shown, window, cx));
            open.previewed = text;
        }
        window.refresh();
        cx.notify();
    }

    /// Put exactly the previewed text on the clipboard.
    pub(super) fn copy_handoff(&mut self, cx: &mut Context<Self>) {
        if self.review.handoff.dialog.is_none() {
            return;
        }
        let Some(document) = self.current_handoff(cx) else {
            self.review.handoff.note = Some(Note {
                text: self.handoff_unavailable(cx),
                alert: true,
                detail: None,
            });
            cx.notify();
            return;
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
    pub(super) fn save_handoff(&mut self, cx: &mut Context<Self>) {
        if self.review.handoff.dialog.is_none() || self.review.handoff.saving {
            return;
        }
        let Some(document) = self.current_handoff(cx) else {
            self.review.handoff.note = Some(Note {
                text: self.handoff_unavailable(cx),
                alert: true,
                detail: None,
            });
            cx.notify();
            return;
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

    /// Why Copy and Save are not available now, in words.
    fn handoff_unavailable(&self, cx: &App) -> String {
        if self.extensions.read(cx).handoff_formats().is_empty() {
            return "No handoff format is available: the plugin that provides one is turned \
                    off or failed to load. Your draft and selection are untouched."
                .to_owned();
        }
        if let Err(why) = self.desired_handoff() {
            return why;
        }
        match self.extensions.read(cx).handoff_state() {
            HandoffState::Failed { message, .. } => message,
            _ => "The handoff is still being prepared.".to_owned(),
        }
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

    fn render_handoff(&self, this: Entity<Proofread>, dialog: Dialog, cx: &mut App) -> Dialog {
        let Some(open) = &self.review.handoff.dialog else {
            return dialog;
        };
        let owner = open.outcome.entity_id();
        let theme = cx.theme();
        let host = self.extensions.read(cx);
        let state = host.handoff_state();
        let formats = host.handoff_formats();
        let format = self.handoff_format(cx);
        let selected = self
            .review
            .findings
            .draft()
            .map_or_else(Vec::new, |draft| draft.selected(Destination::Handoff));
        let desired = self.desired_handoff();
        let document = self.current_handoff(cx);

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

        let mut content = div()
            .id("proofread-handoff")
            .test_support()
            .key_context(crate::HANDOFF_KEY_CONTEXT)
            .on_action({
                let this = this.clone();
                move |_: &crate::CopyHandoff, _, cx| {
                    this.update(cx, |view, cx| view.copy_handoff(cx));
                }
            })
            .on_action({
                let this = this.clone();
                move |_: &crate::SaveHandoff, _, cx| {
                    this.update(cx, |view, cx| view.save_handoff(cx));
                }
            })
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0();

        // What is being handed off, and where the words come from.
        let count_words = if selected.is_empty() {
            "No findings are selected for the handoff. Select findings in the private draft \
             (Ctrl+Alt+D); Copy and Save are not available until one is."
                .to_owned()
        } else {
            format!(
                "{} selected for the handoff:",
                plural(selected.len(), "finding", "findings")
            )
        };
        content = content.child(line("proofread-handoff-selected", count_words.clone()));
        for finding in &selected {
            let words = format!(
                "{}: {}",
                crate::findings::place(finding),
                crate::discussion::first_words(finding.text(), 80)
            );
            content = content.child(
                div()
                    .id(ElementId::Name(
                        format!("proofread-handoff-finding/{}", finding.id().as_str()).into(),
                    ))
                    .role(Role::ListItem)
                    .test_support()
                    .aria_label(words.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .px_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(words),
            );
        }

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
        content = content.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    line("proofread-handoff-format", format_words)
                        .flex_1()
                        .text_xs()
                        .text_color(if format.is_some() {
                            theme.muted_foreground
                        } else {
                            theme.danger
                        }),
                )
                .when(formats.len() > 1, |this_row| {
                    this_row.child(
                        Button::new("proofread-handoff-change-format")
                            .xsmall()
                            .ghost()
                            .label("Change format")
                            .accessibility_label("Use the next handoff format")
                            .on_click({
                                let this = this.clone();
                                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                    this.update(cx, |view, cx| {
                                        view.next_handoff_format(window, cx)
                                    });
                                }
                            }),
                    )
                }),
        );

        // The review it describes: exactly the revisions being read.
        let revisions = &open.revisions;
        let what = match &open.repository {
            HandoffRepository::PullRequest {
                repository, number, ..
            } => match number {
                Some(number) => format!("{repository} pull request #{number}"),
                None => repository.clone(),
            },
            HandoffRepository::Local { name, .. } => format!("the local repository {name}"),
        };
        content = content.child(
            line(
                "proofread-handoff-revisions",
                format!(
                    "Describes {what} as read at head {} (base {}). It names these revisions \
                     exactly, whatever the branch is now.",
                    revisions.head.id(),
                    revisions.base.id()
                ),
            )
            .text_xs()
            .text_color(theme.muted_foreground),
        );
        if let Some(behind) = self.review.revisions.behind() {
            content = content.child(alert(
                "proofread-handoff-newer",
                format!(
                    "A newer revision was announced: {} The handoff still describes the \
                     revisions being read; update the review first to hand off the newer ones.",
                    behind.text(&self.opened_provider_title(cx))
                ),
                false,
            ));
        }

        // Why nothing can be copied yet, or what the last attempt said.
        if let Err(why) = &desired {
            content = content.child(alert("proofread-handoff-blocked", why.clone(), false));
        } else if let HandoffState::Failed { message, .. } = &state {
            content = content.child(alert(
                "proofread-handoff-failed",
                format!("{message} Your draft, selection and outcome are untouched."),
                true,
            ));
        } else if format.is_some() && document.is_none() {
            content = content.child(alert(
                "proofread-handoff-preparing",
                "Preparing the handoff…".to_owned(),
                false,
            ));
        }
        if let Some(note) = &self.review.handoff.note {
            content = content.child(alert(
                "proofread-handoff-note",
                note.text.clone(),
                note.alert,
            ));
            if let Some(detail) = &note.detail {
                content = content.child(
                    div()
                        .id("proofread-handoff-note-detail")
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

        content = content
            .child(
                div()
                    .text_sm()
                    .font_medium()
                    .child("Requested outcome (optional)"),
            )
            .child(
                Textarea::new(&open.outcome)
                    .accessibility_id("proofread-handoff-outcome")
                    .aria_label("Requested outcome of the handoff")
                    .h(rems(5.)),
            );

        // The preview: the document as raw text, which is what is copied and
        // saved.
        let preview_label = match &document {
            Some(document) => format!(
                "Preview of {}: this is the exact text that Copy handoff and Save handoff… use.",
                document.file_name()
            ),
            None => "Preview: nothing to show yet.".to_owned(),
        };
        content = content
            .child(
                div()
                    .id("proofread-handoff-preview-label")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(preview_label.clone())
                    .text_sm()
                    .font_medium()
                    .child(preview_label),
            )
            .child(
                Textarea::new(&open.preview)
                    .readonly(true)
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .accessibility_id("proofread-handoff-preview")
                    .aria_label("Handoff preview")
                    .h(rems(14.)),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Copying or saving sends nothing, starts no agent and records no delivery: you \
                 choose the recipient and how it gets there. Your private findings and both \
                 selections stay exactly as they are. Ctrl+Enter copies · Ctrl+Shift+S saves · \
                 Esc closes",
            ));

        let ready = document.is_some() && !self.review.handoff.saving;
        let close = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |view, cx| view.close_handoff(window, cx));
            }
        };
        let footer = gpui_kit::base::h_flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new("proofread-handoff-close")
                    .small()
                    .ghost()
                    .label("Close")
                    .accessibility_label("Close and keep the selection and the outcome")
                    .on_click(close),
            )
            .child(
                Button::new("proofread-handoff-save")
                    .small()
                    .outline()
                    .label("Save handoff…")
                    .disabled(!ready)
                    .accessibility_label(if ready {
                        "Save handoff: choose where to save the previewed text. Ctrl+Shift+S"
                    } else {
                        "Save handoff, not available yet; the reason is shown above"
                    })
                    .on_click({
                        let this = this.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            this.update(cx, |view, cx| view.save_handoff(cx));
                        }
                    }),
            )
            .child(
                Button::new("proofread-handoff-copy")
                    .small()
                    .outline()
                    .label("Copy handoff")
                    .disabled(!ready)
                    .accessibility_label(if ready {
                        "Copy handoff: put the previewed text on the clipboard. Ctrl+Enter"
                    } else {
                        "Copy handoff, not available yet; the reason is shown above"
                    })
                    .on_click({
                        let this = this.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            this.update(cx, |view, cx| view.copy_handoff(cx));
                        }
                    }),
            );
        dialog
            .title("Agent handoff")
            .child(
                div()
                    .max_h(rems(30.))
                    .overflow_y_scrollbar()
                    .min_w_0()
                    .child(content),
            )
            .footer(footer)
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    if view
                        .review
                        .handoff
                        .dialog
                        .as_ref()
                        .is_some_and(|open| open.outcome.entity_id() == owner)
                    {
                        view.review.handoff.dialog = None;
                        view.extensions
                            .update(cx, |host, cx| host.release_handoff(cx));
                    }
                    view.complete_deferred_close(cx);
                });
            })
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
