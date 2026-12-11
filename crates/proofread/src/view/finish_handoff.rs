//! Finish review: the agent handoff side of the panel.
//!
//! A handoff is a self-contained Markdown task. On this side of the panel the
//! reviewer ticks the findings that belong in it (a selection apart from the
//! GitHub one), says what outcome they want, and reads the document exactly as
//! it will leave: what Copy puts on the clipboard and what Save writes is the
//! text in the preview, byte for byte, because all three are the one document
//! the handoff format returned.
//!
//! A local review whose draft has no findings has nothing to hand off: the
//! panel there is a receipt instead, saying how much of the review is marked
//! reviewed and whether that finishes it (only when the whole review is
//! covered, every file is reviewed, and nothing is still being written or kept
//! with Esc), with Done and the way back to the repository. It never asks for a
//! finding to tick that does not exist.
//!
//! Nothing here launches an agent, opens a terminal, or contacts a service, and
//! nothing records a claim that the handoff was received: after a copy or a save
//! the panel says only what happened. The findings, their ticks, the outcome and
//! the publication history are exactly as they were, so the reviewer may copy
//! again or hand the same findings to someone else.
//!
//! The document is prepared by a handoff format a plugin contributes (the
//! bundled Markdown formatter). The window asks the host with the ticked
//! findings and the review's identity only (`finish_handoff_window.rs`). It is
//! asked again when a tick, the outcome (after a pause in typing, like the
//! GitHub summary), the format or the review changes, and an answer for a
//! request that is no longer the one the panel describes is never previewed,
//! copied or saved.
//!
//! This is the handoff half of the [`FinishPanel`] entity: [`HandoffSide`] is
//! what the panel keeps (what the last copy or save said, the outcome's typing
//! pause, the text in the preview), [`HandoffInputs`] is what the window pushes
//! for the side to draw (the format, the findings and their ticks, the document
//! the host prepared), and the `impl FinishPanel` here draws the side and runs
//! Copy and Save on the text it was pushed. What the reviewer asks for that
//! changes the window's state (a tick, the outcome, the next format) is reported
//! as a [`FinishEvent`].
//!
//! What survives a restart is what the draft keeps: the ticks the reviewer left
//! out and the requested outcome. The chosen format, the side of the panel and
//! what the last copy or save said do not.

use crate::words::plural;
use proofread_ui_reader::coverage::Progress;
use std::path::{Path, PathBuf};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::{IndentInline, InputEvent, OutdentInline, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, rems,
};
use proofread_extensions::{HandoffDocument, HandoffFormat};
use proofread_review::{FindingId, HandoffRepository, HandoffRevisions};

use super::finish_panel::{
    FinishDestination, FinishEvent, FinishIntents, FinishPanel, SUMMARY_PAUSE,
};

/// The review a handoff describes: its repository and its exact revisions.
pub(super) type Subject = (HandoffRepository, HandoffRevisions);

/// The handoff side's two text fields: the outcome the reviewer types and the
/// read-only preview of the document.
pub(super) struct HandoffPane {
    outcome: Entity<TextareaState>,
    preview: Entity<TextareaState>,
    _subscription: Subscription,
}

impl HandoffPane {
    /// The two fields, the outcome holding `outcome`. What is typed is reported
    /// as [`FinishEvent::HandoffOutcome`] from outside the panel's update, so the
    /// window can keep the text and then tell the panel whether it could.
    pub(super) fn new(
        outcome: String,
        intents: &FinishIntents,
        window: &mut Window,
        cx: &mut Context<FinishPanel>,
    ) -> Self {
        let outcome = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("What should be done about these findings? (optional)")
                .default_value(outcome)
        });
        let preview = cx.new(|cx| TextareaState::new(window, cx));
        let intents = intents.clone();
        let subscription = window.subscribe(
            &outcome,
            cx,
            move |outcome, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let typed = outcome.read(cx).value().to_string();
                    intents(FinishEvent::HandoffOutcome(typed), window, cx);
                }
            },
        );
        Self {
            outcome,
            preview,
            _subscription: subscription,
        }
    }
}

/// What the last Copy or Save said.
struct Note {
    text: String,
    alert: bool,
    /// The platform's own words for what went wrong, kept off the main line:
    /// shown smaller beneath it and as a tooltip.
    detail: Option<String>,
}

/// What the panel keeps of the handoff side.
#[derive(Default)]
pub(super) struct HandoffSide {
    /// Whether a save is waiting on the platform's prompt or on the write.
    saving: bool,
    note: Option<Note>,
    /// The text the preview field holds now.
    previewed: String,
    /// Counts the changes of the outcome, so only the last one's pause counts.
    typing: u64,
    /// Whether the outcome changed in the last [`SUMMARY_PAUSE`].
    typing_pending: bool,
}

impl HandoffSide {
    /// The panel opens: nothing said, nothing previewed.
    pub(super) fn reset(&mut self) {
        self.note = None;
        self.saving = false;
        self.previewed = String::new();
        self.typing_pending = false;
    }
}

/// One finding as the handoff side lists it.
pub(super) struct HandoffRow {
    pub(super) id: FindingId,
    pub(super) place: String,
    pub(super) text: String,
    pub(super) ticked: bool,
    /// What the reviewer should know before ticking it for a handoff.
    pub(super) notes: Vec<String>,
}

/// What the handoff side draws and decides on that the window holds, pushed
/// while that side is shown.
#[derive(Default)]
pub(super) struct HandoffInputs {
    /// How many handoff formats plugins offer.
    pub(super) formats: usize,
    /// The format the handoff is asked of.
    pub(super) format: Option<HandoffFormat>,
    /// The review the handoff describes, once it has been read.
    pub(super) subject: Option<Subject>,
    /// What a newer announced revision says, when one was.
    pub(super) behind: Option<String>,
    /// The draft's findings, with their ticks for the handoff.
    pub(super) rows: Vec<HandoffRow>,
    /// How many findings are ticked for the handoff.
    pub(super) selected: usize,
    /// The document that answers what the panel describes now, and only that.
    pub(super) document: Option<HandoffDocument>,
    /// Why the format failed, when it did.
    pub(super) failure: Option<String>,
    /// Why no request can be made from what is decided, when none can.
    pub(super) unprepared: Option<String>,
    /// Whether a finding or a reply is open in its editor.
    pub(super) writing_open: bool,
    /// Whether the draft holds words that are not a finding yet: a draft kept
    /// with Esc, or one a reload found. A review with one of those is not
    /// finished, whatever its coverage.
    pub(super) unsaved_draft: bool,
    /// Whether the review on screen is a local branch comparison: its coverage
    /// is what finishes it, and nothing is sent anywhere from it.
    pub(super) local: bool,
    /// Whether only what is new since the reviewer's last review is shown, so
    /// its coverage finishes that part of the review and not the whole branch.
    pub(super) narrowed: bool,
    /// How much of the review on screen is marked reviewed, when coverage is
    /// shown.
    pub(super) covered: Option<Progress>,
    /// Whether the repository the review was opened from can be returned to.
    pub(super) back_to_repository: bool,
}

impl HandoffInputs {
    /// Whether there is nothing at all to hand off: no finding is in the draft,
    /// so neither Copy nor Save has anything to carry, and asking for a finding
    /// to tick would be asking for one that does not exist.
    pub(super) fn nothing_to_hand_off(&self) -> bool {
        self.rows.is_empty()
    }

    /// Whether the local review on screen is finished, and that can be said
    /// without claims coverage does not support: the whole review is covered
    /// (not only what is new since last time), every file is marked reviewed,
    /// no covered file has changed since it was marked, and the draft holds
    /// nothing still being written or kept for later.
    pub(super) fn finished(&self) -> bool {
        self.local
            && self.nothing_to_hand_off()
            && !self.narrowed
            && !self.writing_open
            && !self.unsaved_draft
            && self.covered.as_ref().is_some_and(|covered| {
                covered.files > 0 && covered.reviewed == covered.files && covered.needs_look == 0
            })
    }
}

/// Why Copy and Save are not available, and how to say it.
struct Block {
    id: &'static str,
    words: String,
    alert: bool,
    /// Something is being prepared: the words come with the indicator.
    busy: bool,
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

impl FinishPanel {
    /// Whether the panel is open on the handoff side.
    fn handoff_side_open(&self) -> bool {
        self.is_open() && self.destination() == FinishDestination::Handoff
    }

    /// Say nothing about the last copy or save.
    pub(super) fn clear_handoff_note(&mut self) {
        self.handoff.note = None;
    }

    /// Whether the outcome changed in the last [`SUMMARY_PAUSE`].
    pub(super) fn handoff_typing_pending(&self) -> bool {
        self.handoff.typing_pending
    }

    /// The text the preview field holds now.
    pub(super) fn handoff_previewed(&self) -> &str {
        &self.handoff.previewed
    }

    /// The side is left or the panel closes: the outcome's pause is over.
    pub(super) fn release_handoff_side(&mut self) {
        self.handoff.typing_pending = false;
    }

    /// Show `text` in the preview.
    pub(super) fn show_preview(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self.open.as_ref().map(|open| open.handoff.preview.clone()) else {
            return;
        };
        let shown = text.clone();
        preview.update(cx, |state, cx| state.set_value(shown, window, cx));
        self.handoff.previewed = text;
    }

    /// The outcome changed, and the window could keep it (`kept`) or not: the
    /// document is prepared again once the reviewer pauses, and until then it
    /// is out of date.
    pub(super) fn outcome_changed(&mut self, kept: bool, cx: &mut Context<Self>) {
        self.handoff.note = if !kept {
            Some(Note {
                text: "This outcome is too long to keep.".to_owned(),
                alert: true,
                detail: None,
            })
        } else {
            None
        };
        let state = &mut self.handoff;
        state.typing = state.typing.wrapping_add(1);
        state.typing_pending = true;
        let generation = state.typing;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SUMMARY_PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                if this.handoff.typing == generation {
                    this.handoff.typing_pending = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Put exactly the previewed text on the clipboard, and say whether it was.
    pub(super) fn copy_handoff(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.handoff_side_open() {
            return false;
        }
        let document = match (self.handoff_block(cx), self.inputs.handoff.document.clone()) {
            (None, Some(document)) => document,
            (block, _) => {
                self.handoff.note = Some(Note {
                    text: block.map_or_else(Self::handoff_unprepared, |block| block.words),
                    alert: true,
                    detail: None,
                });
                cx.notify();
                return false;
            }
        };
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            document.text().to_owned(),
        ));
        self.handoff.note = Some(Note {
            text: "Copied to the clipboard.".to_owned(),
            alert: false,
            detail: None,
        });
        cx.notify();
        true
    }

    /// Ask where to save exactly the previewed text, and write it there.
    pub(super) fn save_handoff(&mut self, cx: &mut Context<Self>) {
        if !self.handoff_side_open() || self.handoff.saving {
            return;
        }
        let document = match (self.handoff_block(cx), self.inputs.handoff.document.clone()) {
            (None, Some(document)) => document,
            (block, _) => {
                self.handoff.note = Some(Note {
                    text: block.map_or_else(Self::handoff_unprepared, |block| block.words),
                    alert: true,
                    detail: None,
                });
                cx.notify();
                return;
            }
        };
        let text = document.text().to_owned();
        let prompt = cx.prompt_for_new_path(&save_directory(), Some(document.file_name()));
        self.handoff.saving = true;
        self.handoff.note = None;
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
                this.handoff.saving = false;
                this.handoff.note = outcome;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The words for a handoff that is not there although nothing says why.
    fn handoff_unprepared() -> String {
        "The handoff is still being prepared.".to_owned()
    }

    /// Why Copy and Save are not available now, or `None` when they are.
    fn handoff_block(&self, cx: &App) -> Option<Block> {
        let inputs = &self.inputs.handoff;
        if inputs.formats == 0 {
            return Some(Block {
                id: "proofread-finish-handoff-blocked",
                words: "No handoff format is available: the plugin that provides one is turned \
                        off or failed to load. Your draft and selection are untouched."
                    .to_owned(),
                alert: true,
                busy: false,
            });
        }

        let blocked = |words: String| Block {
            id: "proofread-finish-handoff-blocked",
            words,
            alert: false,
            busy: false,
        };
        if let Some(why) = &inputs.unprepared {
            return Some(blocked(if inputs.selected == 0 {
                if inputs.rows.is_empty() {
                    "There are no findings to hand off, so there is nothing to copy or save. \
                     Nothing is sent either way."
                        .to_owned()
                } else {
                    "Nothing is ticked, so there is nothing to copy or save. Tick a finding."
                        .to_owned()
                }
            } else {
                why.clone()
            }));
        }
        if inputs.writing_open {
            return Some(blocked(format!(
                "A finding or a reply is still open in its editor. Save it ({}) or \
                     cancel it first; nothing is lost either way.",
                proofread_keys::save_text(cx)
            )));
        }
        if self.handoff.typing_pending {
            return Some(blocked(
                "The text is prepared again when you stop typing.".to_owned(),
            ));
        }
        if inputs.document.is_none() {
            return Some(match &inputs.failure {
                Some(message) => Block {
                    id: "proofread-finish-handoff-failed",
                    words: format!("{message} Your draft, ticks and outcome are untouched."),
                    alert: true,
                    busy: false,
                },
                None => Block {
                    id: "proofread-finish-handoff-preparing",
                    words: "Preparing the handoff".to_owned(),
                    alert: false,
                    busy: true,
                },
            });
        }
        if self.handoff.saving {
            return Some(blocked("Waiting for the save prompt.".to_owned()));
        }
        None
    }

    /// The handoff side of a local review whose draft has no findings: how much
    /// of the review is marked reviewed, whether that finishes it, and the way
    /// out. Nothing can be copied or saved, so neither is offered, and nothing
    /// asks for a finding to tick.
    fn finish_without_findings(&self) -> (Vec<AnyElement>, AnyElement) {
        let inputs = &self.inputs.handoff;
        let words = self.nothing_to_hand_off_words();
        let body: Vec<AnyElement> = vec![
            div()
                .id("proofread-finish-nothing-to-hand-off")
                .role(Role::Status)
                .test_support()
                .aria_label(words.clone())
                .min_w_0()
                .whitespace_normal()
                .text_base()
                .child(words)
                .into_any_element(),
        ];
        let foot = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1())
                    .when(inputs.back_to_repository, |row| {
                        row.child(
                            Button::new("proofread-finish-back-to-repository")
                                .small()
                                .outline()
                                .label("Back to the repository")
                                .accessibility_label(
                                    "Back to the repository: close Finish review and leave this \
                                     review",
                                )
                                .on_click(self.on(|| FinishEvent::BackToRepository)),
                        )
                    })
                    .child(
                        Button::new("proofread-finish-done")
                            .small()
                            .primary()
                            .label("Done")
                            .accessibility_label(
                                "Done: close Finish review; the marks stay on this device",
                            )
                            .on_click(self.on(|| FinishEvent::Close)),
                    ),
            )
            .into_any_element();
        (body, foot)
    }

    /// What a local review with nothing to hand off has to say for itself, in a
    /// line or two. It claims no more than coverage supports: a review is called
    /// finished only when the whole review is covered and every file is reviewed,
    /// and never when the panel shows only what is new since last time, while a
    /// finding is still being written, or while words kept with Esc are waiting
    /// to become one. Without coverage it claims nothing.
    fn nothing_to_hand_off_words(&self) -> String {
        let inputs = &self.inputs.handoff;
        let marks = match &inputs.covered {
            Some(covered) => format!("{}. ", covered.phrase()),
            None => String::new(),
        };
        if inputs.narrowed {
            return format!(
                "{marks}Only what is new since your last review is shown, so these marks do not \
                 finish the whole branch."
            );
        }
        if inputs.writing_open {
            return format!("{marks}A finding is still being written.");
        }
        if inputs.unsaved_draft {
            return format!("{marks}A paused finding is kept for later.");
        }
        match &inputs.covered {
            Some(covered)
                if covered.files > 0
                    && covered.reviewed == covered.files
                    && covered.needs_look == 0 =>
            {
                format!("{marks}No findings. Your marks are saved on this device.")
            }
            Some(covered) if covered.files > 0 => {
                format!("{marks}Keep reading, or return to the repository.")
            }
            _ => "No findings. Nothing is sent anywhere.".to_owned(),
        }
    }

    /// The handoff's side of the panel: its body, top to bottom, and its foot.
    pub(super) fn finish_handoff(
        &self,
        pane: &HandoffPane,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let theme = cx.theme().clone();
        let inputs = &self.inputs.handoff;
        // A local review with nothing to hand off has no handoff to prepare:
        // the panel says how far the review got and how to leave it, rather
        // than offering Copy and Save for a document that cannot exist.
        if inputs.local && inputs.nothing_to_hand_off() {
            return self.finish_without_findings();
        }
        let formats = inputs.formats;
        let format = inputs.format.clone();
        let selected = inputs.selected;
        let state = &self.handoff;
        let line = |id: &'static str, text: String| {
            div()
                .id(id)
                .role(Role::Label)
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_base()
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
                .text_size(proofread_theme::SMALL)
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
                        .text_size(proofread_theme::SMALL)
                        .text_color(if format.is_some() {
                            theme.muted_foreground
                        } else {
                            theme.danger
                        }),
                )
                .when(formats > 1, |row| {
                    row.child(
                        Button::new("proofread-finish-handoff-change-format")
                            .xsmall()
                            .ghost()
                            .label("Change format")
                            .accessibility_label("Use the next handoff format")
                            .on_click(self.on(|| FinishEvent::HandoffNextFormat)),
                    )
                })
                .into_any_element(),
        );

        // The review it describes: exactly the revisions being read.
        if let Some((repository, revisions)) = &inputs.subject {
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
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .into_any_element(),
            );
        }
        if let Some(behind) = &inputs.behind {
            body.push(
                alert(
                    "proofread-finish-handoff-newer",
                    format!(
                        "A newer revision was announced: {} The handoff still describes the \
                         revisions being read; update the review first to hand off the newer \
                         ones.",
                        behind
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
                .text_base()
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
                    Textarea::new(&pane.outcome)
                        .accessibility_id("proofread-finish-handoff-outcome")
                        .aria_label("Requested outcome of the handoff")
                        .h(rems(5.)),
                )
                .into_any_element(),
        );

        // The findings, in full, with a tick each.
        let count_words = if inputs.rows.is_empty() {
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
        for row in &inputs.rows {
            body.push(self.handoff_row(row, cx));
        }

        // The preview: the document as raw text, which is what is copied and
        // saved.
        let document = inputs.document.clone();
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
                .text_base()
                .font_medium()
                .child(preview_label)
                .into_any_element(),
        );
        body.push(
            Textarea::new(&pane.preview)
                .readonly(true)
                .font_family(theme.mono_font_family.clone())
                .text_size(proofread_theme::SMALL)
                .accessibility_id("proofread-finish-handoff-preview")
                .aria_label("Handoff preview")
                .h(rems(14.))
                .into_any_element(),
        );
        body.push(
            div()
                .text_size(proofread_theme::SMALL)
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
            foot = if block.busy {
                foot.child(super::loading::busy_line(block.id, block.words.clone(), cx))
            } else {
                foot.child(alert(block.id, block.words.clone(), block.alert))
            };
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
                        .text_size(proofread_theme::SMALL)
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
                            .on_click(self.on(|| FinishEvent::Close)),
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
                            .on_click(self.on(|| FinishEvent::HandoffSave)),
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
                            .on_click(self.on(|| FinishEvent::HandoffCopy)),
                    ),
            )
            .into_any_element();
        (body, foot)
    }

    /// One finding: its tick, its place and its words in full, and anything the
    /// reviewer should know before ticking it for a handoff.
    fn handoff_row(&self, row: &HandoffRow, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id: FindingId = row.id.clone();
        let ticked = row.ticked;
        let place = row.place.clone();
        let notes = row.notes.clone();
        let name = if notes.is_empty() {
            format!("{place}: {}", row.text)
        } else {
            format!("{place}: {} · {}", row.text, notes.join(" "))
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
                .on_click(self.on::<bool, _>(move || FinishEvent::HandoffTick(tick_id.clone()))),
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
                            .text_size(proofread_theme::SMALL)
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(place),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_normal()
                            .text_base()
                            .child(row.text.clone()),
                    )
                    .children(notes.into_iter().map(|note| {
                        div()
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(proofread_theme::SMALL)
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
