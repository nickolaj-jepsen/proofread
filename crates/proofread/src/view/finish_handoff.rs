use crate::words::plural;
use proofread_ui_reader::coverage::Progress;
use std::path::{Path, PathBuf};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::{InputEvent, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, rems,
};
use proofread_extensions::{HandoffDocument, HandoffFormat};
use proofread_review::{FindingId, HandoffRepository, HandoffRevisions};
use proofread_ui_text::MarkdownField;

use super::finish_panel::{
    FinishDestination, FinishEvent, FinishIntents, FinishPanel, SUMMARY_PAUSE, section,
};

pub(super) type Subject = (HandoffRepository, HandoffRevisions);

pub(super) struct HandoffPane {
    outcome: Entity<TextareaState>,
    preview: Entity<TextareaState>,
    _subscription: Subscription,
}

impl HandoffPane {
    /// What is typed is reported as [`FinishEvent::HandoffOutcome`] from outside
    /// the panel's update, so the window can keep the text and then tell the
    /// panel whether it could.
    pub(super) fn new(
        outcome: String,
        intents: &FinishIntents,
        window: &mut Window,
        cx: &mut Context<FinishPanel>,
    ) -> Self {
        let outcome = MarkdownField::state(
            "What should be done about these findings? (optional)",
            outcome,
            window,
            cx,
        );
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

/// Why a handoff that lists the commits of the change lists none.
pub(super) enum CommitsProblem {
    Failed(String),
    /// By the forge of this name.
    Unsupported(String),
}

struct Note {
    text: String,
    alert: bool,
    detail: Option<String>,
}

#[derive(Default)]
pub(super) struct HandoffSide {
    saving: bool,
    note: Option<Note>,
    /// What was copied or saved, as the note says.
    handed: Option<String>,
    previewed: String,
    typing: u64,
    typing_pending: bool,
}

impl HandoffSide {
    pub(super) fn reset(&mut self) {
        self.note = None;
        self.handed = None;
        self.saving = false;
        self.previewed = String::new();
        self.typing_pending = false;
    }
}

pub(super) struct HandoffRow {
    pub(super) id: FindingId,
    pub(super) place: String,
    pub(super) text: String,
    pub(super) ticked: bool,
    pub(super) notes: Vec<String>,
}

#[derive(Default)]
pub(super) struct HandoffInputs {
    pub(super) formats: usize,
    /// Where saving starts, as it is written in the settings.
    pub(super) folder: String,
    pub(super) format: Option<HandoffFormat>,
    pub(super) subject: Option<Subject>,
    pub(super) behind: Option<String>,
    pub(super) rows: Vec<HandoffRow>,
    pub(super) selected: usize,
    pub(super) document: Option<HandoffDocument>,
    pub(super) failure: Option<String>,
    pub(super) unprepared: Option<String>,
    pub(super) commits: Option<CommitsProblem>,
    pub(super) writing_open: bool,
    pub(super) unsaved_draft: bool,
    pub(super) local: bool,
    pub(super) narrowed: bool,
    pub(super) covered: Option<Progress>,
    pub(super) back_to_repository: bool,
}

impl HandoffInputs {
    pub(super) fn nothing_to_hand_off(&self) -> bool {
        self.rows.is_empty()
    }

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

struct Block {
    id: &'static str,
    words: String,
    alert: bool,
    busy: bool,
}

fn prompt_unavailable(error: &str) -> Note {
    Note {
        text: "Saving needs your desktop's file chooser, and it could not be opened here. \
               Nothing was written. Copy handoff still works."
            .to_owned(),
        alert: true,
        detail: Some(error.to_owned()),
    }
}

/// The folder a setting names, when it is one that is there.
pub(super) fn existing_folder(typed: &str) -> Option<PathBuf> {
    let folder = super::open_repository::expand_home(typed);
    (folder.is_absolute() && folder.is_dir()).then_some(folder)
}

/// The review's own repository is never proposed, so a saved handoff does not
/// appear as a change in it.
fn home_folder() -> PathBuf {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|path| path.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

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
    fn handoff_side_open(&self) -> bool {
        self.is_open() && self.destination() == FinishDestination::Handoff
    }

    pub(super) fn clear_handoff_note(&mut self) {
        self.handoff.note = None;
    }

    pub(super) fn handoff_typing_pending(&self) -> bool {
        self.handoff.typing_pending
    }

    pub(super) fn handoff_previewed(&self) -> &str {
        &self.handoff.previewed
    }

    pub(super) fn release_handoff_side(&mut self) {
        self.handoff.typing_pending = false;
    }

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
        let is_other = |handed: &mut String| !text.is_empty() && *handed != text;
        if self.handoff.handed.take_if(is_other).is_some() {
            self.handoff.note = None;
        }
        self.handoff.previewed = text;
    }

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
        self.handoff.handed = Some(document.text().to_owned());
        cx.notify();
        true
    }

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
        let folder = existing_folder(&self.inputs.handoff.folder);
        let missing = folder.is_none().then(|| {
            format!(
                " The folder for saved handoffs, {}, is not there.",
                self.inputs.handoff.folder
            )
        });
        let prompt = cx.prompt_for_new_path(
            &folder.unwrap_or_else(home_folder),
            Some(document.file_name()),
        );
        self.handoff.saving = true;
        self.handoff.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let chosen = prompt.await;
            let mut handed = None;
            let mut outcome = match chosen {
                Ok(Ok(Some(path))) => {
                    let (target, written) = (path.clone(), text.clone());
                    let written = cx
                        .background_spawn(async move { write_atomic(&target, &written) })
                        .await;
                    handed = written.is_ok().then_some(text);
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
                Ok(Ok(None)) | Err(_) => Some(Note {
                    text: "Save cancelled. Nothing was written.".to_owned(),
                    alert: false,
                    detail: None,
                }),
            };
            if let (Some(note), Some(missing)) = (&mut outcome, missing) {
                note.text.push_str(&missing);
            }
            this.update(cx, |this, cx| {
                let side = &mut this.handoff;
                side.saving = false;
                let is_other = handed
                    .as_ref()
                    .is_some_and(|text| !side.previewed.is_empty() && *text != side.previewed);
                if let Some(note) = outcome.as_mut().filter(|_| is_other) {
                    note.text.push_str(" The handoff has changed since.");
                }
                side.note = outcome;
                side.handed = handed.filter(|_| !is_other);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn handoff_unprepared() -> String {
        "The handoff is still being prepared.".to_owned()
    }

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
                .text_size(proofread_theme::BODY)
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

    pub(super) fn finish_handoff(
        &self,
        pane: &HandoffPane,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let theme = cx.theme().clone();
        let inputs = &self.inputs.handoff;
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
                .text_size(proofread_theme::BODY)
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
        // Each entry is one section: the body's gap separates them.
        let mut body: Vec<AnyElement> = Vec::new();
        let mut parts: Vec<AnyElement> = Vec::new();

        let (format_aria, format_visible, format_tip) = match &format {
            Some(format) => (
                format!(
                    "Format: {} ({}, from the plugin {})",
                    format.title(),
                    format.media_type(),
                    format.plugin()
                ),
                format!("Format: {}", format.title()),
                Some(format!(
                    "{} · from plugin {}",
                    format.media_type(),
                    format.plugin()
                )),
            ),
            None => {
                let missing = "No handoff format is available: the plugin that provides one is \
                               turned off or failed to load. Your draft and selection are \
                               untouched."
                    .to_owned();
                (missing.clone(), missing, None)
            }
        };
        parts.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("proofread-finish-handoff-format")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(format_aria)
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal()
                        .text_size(proofread_theme::SMALL)
                        .text_color(if format.is_some() {
                            theme.muted_foreground
                        } else {
                            theme.danger
                        })
                        .when_some(format_tip, |this, tip| {
                            this.tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                    .build(window, cx)
                            })
                        })
                        .child(format_visible),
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
            let revisions_aria = format!(
                "Describes {what} as read at head {} (base {}). It names these revisions \
                 exactly, whatever the branch is now.",
                revisions.head.id(),
                revisions.base.id()
            );
            let revisions_visible = format!(
                "Describes {what} at {} (base {}).",
                proofread_comparison::short_revision(revisions.head.id()),
                proofread_comparison::short_revision(revisions.base.id())
            );
            let revisions_tip = format!(
                "Pinned head {}\nPinned base {}",
                revisions.head.id(),
                revisions.base.id()
            );
            parts.push(
                div()
                    .id("proofread-finish-handoff-revisions")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(revisions_aria)
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(revisions_tip.clone())
                            .build(window, cx)
                    })
                    .child(revisions_visible)
                    .into_any_element(),
            );
        }
        if let Some(behind) = &inputs.behind {
            parts.push(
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

        body.push(section(std::mem::take(&mut parts)));

        parts.push(
            div()
                .text_size(proofread_theme::BODY)
                .font_medium()
                .child("Requested outcome (optional)")
                .into_any_element(),
        );
        parts.push(
            MarkdownField::new(&pane.outcome)
                .accessibility_id("proofread-finish-handoff-outcome")
                .aria_label("Requested outcome of the handoff")
                .tab_moves_focus()
                .into_any_element(),
        );

        body.push(section(std::mem::take(&mut parts)));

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
        parts.push(
            line("proofread-finish-handoff-selected", count_words)
                .font_medium()
                .into_any_element(),
        );
        for row in &inputs.rows {
            parts.push(self.handoff_row(row, cx));
        }

        body.push(section(std::mem::take(&mut parts)));

        let document = inputs.document.clone();
        let (preview_aria, preview_detail) = match &document {
            Some(document) => (
                format!(
                    "Preview of {}: this is the exact text that Copy handoff and Save handoff… use.",
                    document.file_name()
                ),
                document.file_name().to_owned(),
            ),
            None => (
                "Preview: nothing to show yet.".to_owned(),
                "nothing to show yet".to_owned(),
            ),
        };
        parts.push(
            div()
                .id("proofread-finish-handoff-preview-label")
                .role(Role::Label)
                .test_support()
                .aria_label(preview_aria)
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x_2()
                .text_size(proofread_theme::BODY)
                .font_medium()
                .child("Preview")
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .font_normal()
                        .text_color(theme.muted_foreground)
                        .child(preview_detail),
                )
                .into_any_element(),
        );
        parts.push(
            Textarea::new(&pane.preview)
                .readonly(true)
                .font_family(theme.mono_font_family.clone())
                .text_size(proofread_theme::SMALL)
                .accessibility_id("proofread-finish-handoff-preview")
                .aria_label("Handoff preview")
                .h(rems(14.))
                .into_any_element(),
        );
        parts.push(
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
        body.push(section(parts));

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
        if let Some(problem) = &inputs.commits {
            let (words, can_retry) = match problem {
                CommitsProblem::Failed(why) => (
                    format!("The commits could not be read, so the handoff lists none. {why}"),
                    true,
                ),
                CommitsProblem::Unsupported(forge) => (
                    format!(
                        "{forge} does not list a pull request's commits, so the handoff lists \
                         none."
                    ),
                    false,
                ),
            };
            foot = foot.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(alert("proofread-finish-handoff-commits", words, can_retry))
                    .when(can_retry, |row| {
                        row.child(
                            Button::new("proofread-finish-handoff-commits-retry")
                                .small()
                                .outline()
                                .label("Try again")
                                .accessibility_label("Try reading the commits again")
                                .on_click(self.on(|| FinishEvent::HandoffReadCommits)),
                        )
                    }),
            );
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
                            .text_size(proofread_theme::BODY)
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
