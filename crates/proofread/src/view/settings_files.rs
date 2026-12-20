//! What Proofread keeps on this device, where that is, and what can go.

use std::path::{Path, PathBuf};

use gpui_kit::SharedString;
use gpui_kit::component::setting::{SettingItem, SettingPage};
use proofread_editor::{Start, find_program, launch};
use proofread_extensions::{OrphanLook, OrphanedSecrets};
use proofread_theme::{SMALL, at_base};

use super::plugin_switch::bytes;
use super::settings_accounts::{answers, sentence};
use super::settings_editor::EDITOR_ROW;
use super::settings_pages::{About, RowName, SettingsPages, element_id, headed, row_id, title_of};
use super::*;
use crate::device_files::{Cleared, Kept, Old, Place, Size};
use crate::editor::{Chosen, environment, path};

/// The setting the palette names when it means the page.
pub(super) const FILES: &str = "files";
pub(super) const FILES_NAME: &str = "files on this device";

pub(super) const PREFERENCES_ROW: &str = "preferences-file";
pub(super) const REVIEWS_ROW: &str = "review-files";
pub(super) const COPIES_ROW: &str = "uncommitted-copies";
pub(super) const VERSION_ROW: &str = "version";

/// Where it stands among the pages.
pub(super) const PAGE: usize = super::settings_pages::FIRST_PAGES - 1;

const TITLE: &str = "Files on this device";

const LOOKING: &str = "Reading how much there is…";
const DELETING: &str = "Deleting…";

/// In each repository.
const COPIES_FOLDER: &str = ".git/proofread/snapshots";

#[derive(Default)]
pub(super) struct DeviceFiles {
    /// None until the page was shown.
    found: Option<Found>,
    look: Option<Task<()>>,
    asking: Option<Asking>,
    /// The row whose question was answered with a yes.
    deleting: Option<SharedString>,
    cleared: Option<Cleared>,
    /// What went wrong in a row.
    problem: Option<(SharedString, String)>,
}

struct Found {
    has_preferences: bool,
    reviews_size: Option<Size>,
    has_reviews_folder: bool,
    kept: Kept,
    orphans: Vec<OrphanedSecrets>,
}

#[derive(Clone, PartialEq, Eq)]
enum Asking {
    Copies(Old),
    Secrets(OrphanedSecrets),
}

struct Question {
    id: SharedString,
    title: String,
    about: String,
    yes: &'static str,
}

fn orphan_row(plugin: &str) -> SharedString {
    format!("plugin-secrets-orphaned/{plugin}").into()
}

fn count_of(count: usize, one: &str, more: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {more}"),
    }
}

/// From the home folder on, as a person would write it.
fn short_path(path: &Path) -> String {
    let home = std::env::home_dir().filter(|home| home.parent().is_some());
    match home.and_then(|home| Some(path.strip_prefix(home).ok()?.to_owned())) {
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

impl Proofread {
    fn place_of_files(&self, cx: &App) -> Place {
        let local = self.local.read(cx);
        let repository = local.summary().filter(|_| !local.host().is_remote());
        Place {
            store: self.state_store.clone(),
            known: self.reviews.known().to_vec(),
            open: self.current_saved_review(cx),
            repository: repository.map(|summary| summary.path().to_path_buf()),
        }
    }
}

impl SettingsPages {
    /// The first time that the page, or what a search finds on it, is drawn.
    pub(super) fn look_at_shown_files(&mut self, cx: &mut Context<Self>) {
        if self.files.found.is_some() || self.files.look.is_some() {
            return;
        }
        let state = self.state.read(cx);
        if state.selected_index().page_ix == PAGE || !state.query(cx).is_empty() {
            self.look_at_files(cx);
        }
    }

    pub(super) fn look_at_files_again(&mut self, cx: &mut Context<Self>) {
        if self.files.found.is_some() {
            self.look_at_files(cx);
        }
    }

    fn look_at_files(&mut self, cx: &mut Context<Self>) {
        let app = self.app.clone();
        self.files.look = Some(cx.spawn(async move |this, cx| {
            let Ok(place) = app.read_with(cx, |app, cx| app.place_of_files(cx)) else {
                return;
            };
            let Ok((file, orphans)) = this.read_with(cx, |this, cx| {
                (this.preferences_file(cx), this.orphan_look(cx))
            }) else {
                return;
            };
            let look = cx.background_spawn(async move {
                Found {
                    has_preferences: file.is_some_and(|file| file.exists()),
                    reviews_size: place.reviews_size(),
                    has_reviews_folder: place.reviews_folder().is_some_and(Path::is_dir),
                    kept: place.look(),
                    orphans: orphans.map(|look| look.find()).unwrap_or_default(),
                }
            });
            let found = look.await;
            this.update(cx, |this, cx| {
                this.files.found = Some(found);
                this.files.look = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// `None` also while a `managed.json` that is there has never been read:
    /// nobody knows then which plugins it installs, and theirs are not gone.
    fn orphan_look(&self, cx: &App) -> Option<OrphanLook> {
        let layers = self.preferences.read(cx).layers();
        if layers.has_managed() && !layers.is_managed_known() {
            return None;
        }
        self.extensions.read(cx).look_for_orphaned_secrets()
    }

    fn preferences_file(&self, cx: &App) -> Option<PathBuf> {
        let files = self.preferences.read(cx).layers().files();
        files.map(|files| files.preferences().to_path_buf())
    }

    fn reviews_folder(&self, cx: &App) -> Option<PathBuf> {
        let app = self.app.upgrade()?;
        let store = app.read(cx).state_store.as_ref()?;
        store.path().parent().map(Path::to_path_buf)
    }

    /// In the chosen editor, if it is a file, or else in what the desktop opens
    /// it with: that editor can be the very setting that is wrong in the file.
    fn open_on_device(
        &mut self,
        row: &'static str,
        target: PathBuf,
        is_file: bool,
        cx: &mut Context<Self>,
    ) {
        const OPENER: &str = if cfg!(target_os = "macos") {
            "open"
        } else if cfg!(windows) {
            "explorer"
        } else {
            "xdg-open"
        };
        self.files.problem = None;
        let chosen = Chosen::of(self.preferences.read(cx)).filter(|_| is_file);
        let environment = environment(cx);
        let opening = cx.background_spawn(async move {
            if !target.exists() {
                return Err(format!("There is no {} yet.", short_path(&target)));
            }
            let path = path(&environment);
            let begin = |start: Result<Start, String>| {
                let started = launch(&start?, &environment);
                started.map_err(|why| why.to_string())
            };
            let in_editor = chosen.map(|chosen| begin(chosen.start(path, &target, None)));
            if matches!(in_editor, Some(Ok(()))) {
                return Ok(());
            }
            let opener = find_program(OPENER, path)
                .ok_or_else(|| format!("{OPENER} was not found on your PATH."));
            let opened = begin(opener.map(|program| Start {
                program,
                arguments: vec![target.into()],
            }));
            let why_not = [
                in_editor.and_then(Result::err),
                opened.as_ref().err().cloned(),
            ];
            let why_not = why_not.into_iter().flatten().map(|why| sentence(&why));
            opened.map_err(|_| {
                let mut said: Vec<String> = why_not.collect();
                if is_file {
                    let setting = title_of(EDITOR_ROW);
                    said.push(format!(
                        "You can choose an editor under Reviewing: {setting}."
                    ));
                }
                said.join(" ")
            })
        });
        cx.spawn(async move |this, cx| {
            let ended = opening.await;
            this.update(cx, |this, cx| {
                this.files.problem = ended.err().map(|why| (row.into(), why));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn ask_about_files(
        &mut self,
        row: SharedString,
        asking: Option<Asking>,
        cx: &mut Context<Self>,
    ) {
        self.files.asking = asking;
        self.files.problem = None;
        self.files.cleared = None;
        self.want(row, cx);
    }

    fn delete_asked(&mut self, cx: &mut Context<Self>) {
        let Some(asked) = self.files.asking.take() else {
            return;
        };
        self.files.deleting = Some(match &asked {
            Asking::Copies(_) => COPIES_ROW.into(),
            Asking::Secrets(secrets) => orphan_row(&secrets.plugin),
        });
        let app = self.app.clone();
        // It goes on when the settings close.
        cx.spawn(async move |this, cx| {
            let ended = match asked {
                Asking::Copies(old) => {
                    let Ok(place) = app.read_with(cx, |app, cx| app.place_of_files(cx)) else {
                        return;
                    };
                    let clear = cx.background_spawn(async move { place.clear(&old) });
                    (COPIES_ROW.into(), Ok(clear.await))
                }
                Asking::Secrets(secrets) => {
                    let row = orphan_row(&secrets.plugin);
                    let Ok(look) = this.read_with(cx, |this, cx| this.orphan_look(cx)) else {
                        return;
                    };
                    let deleted = match look {
                        Some(look) => {
                            cx.background_spawn(async move { look.delete(&secrets) })
                                .await
                        }
                        None => Err("It is not known now whether the plugin is gone, as \
                                     managed.json cannot be read."
                            .to_owned()),
                    };
                    (row, Err(deleted.err()))
                }
            };
            this.update(cx, |this, cx| {
                this.files.deleting = None;
                let (row, ended) = ended;
                match ended {
                    Ok(cleared) => this.files.cleared = Some(cleared),
                    Err(why) => this.files.problem = why.map(|why| (row.clone(), why)),
                }
                this.look_at_files(cx);
                this.want(row, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn problem_in(&self, row: &str) -> Option<String> {
        let problem = self.files.problem.as_ref();
        let problem = problem.filter(|(at, _)| *at == row);
        problem.map(|(_, why)| why.clone())
    }

    pub(super) fn files_page(&self, cx: &App) -> SettingPage {
        let version = env!("CARGO_PKG_VERSION");
        let page = self.page(TITLE, IconName::HardDrive).group(headed(
            "Kept here",
            vec![
                self.preferences_row(cx),
                self.reviews_row(cx),
                self.copies_row(),
            ],
        ));
        let orphans = self.files.found.iter().flat_map(|found| &found.orphans);
        let orphans: Vec<SettingItem> = orphans.map(|it| self.orphan_item(it)).collect();
        let page = if orphans.is_empty() {
            page
        } else {
            page.group(headed("Secrets of plugins that are gone", orphans))
        };
        page.group(headed(
            format!("Proofread {version}"),
            vec![self.version_row(version)],
        ))
    }

    fn preferences_row(&self, cx: &App) -> SettingItem {
        let file = self.preferences_file(cx);
        let is_there = self
            .files
            .found
            .as_ref()
            .is_none_or(|it| it.has_preferences);
        let about = "Everything on these pages except accounts and secrets. You can also edit it \
                     by hand.";
        let help = match &file {
            None => "There is no settings folder, so nothing is saved.".to_owned(),
            Some(file) if is_there => format!("{about}\n{}", short_path(file)),
            Some(file) => format!(
                "{about} It is written once you change a setting.\n{}",
                short_path(file)
            ),
        };
        let file = file.filter(|_| is_there);
        self.opening_row(PREFERENCES_ROW, help, "Open file", file, true)
    }

    fn reviews_row(&self, cx: &App) -> SettingItem {
        let folder = self.reviews_folder(cx);
        let found = self.files.found.as_ref();
        let help = match &folder {
            None => "There is no folder to keep them in, so they go when you close Proofread."
                .to_owned(),
            Some(folder) => {
                let advice = "Back these up. Nothing here is on GitHub until you send it.";
                let about = match found.map(|found| found.reviews_size) {
                    None => format!("{LOOKING} {advice}"),
                    Some(None) => "Nothing yet.".to_owned(),
                    Some(Some(Size {
                        bytes: size,
                        is_more,
                    })) => {
                        let more = if is_more { "More than " } else { "" };
                        format!("{more}{}. {advice}", bytes(size))
                    }
                };
                format!("{about}\n{}", short_path(folder))
            }
        };
        let folder = folder.filter(|_| found.is_none_or(|found| found.has_reviews_folder));
        self.opening_row(REVIEWS_ROW, help, "Open folder", folder, false)
    }

    fn opening_row(
        &self,
        id: &'static str,
        help: String,
        label: &'static str,
        target: Option<PathBuf>,
        is_file: bool,
    ) -> SettingItem {
        let about = About {
            help,
            problem: self.problem_in(id),
        };
        let this = self.this.clone();
        let row = self.plain_row(id.into(), about, None, move |_, _, _| {
            let (this, open) = (this.clone(), target.clone());
            Button::new(element_id("proofread-files-open", id))
                .small()
                .outline()
                .label(label)
                .accessibility_label(format!("{label}: {}", title_of(id)))
                .disabled(target.is_none())
                .on_click(move |_, _, cx| {
                    let Some(open) = open.clone() else {
                        return;
                    };
                    this.update(cx, |this, cx| this.open_on_device(id, open, is_file, cx))
                        .ok();
                })
                .into_any_element()
        });
        found_by_page(row)
    }

    fn copies_row(&self) -> SettingItem {
        if let Some(Asking::Copies(old)) = &self.files.asking {
            let (what, about, yes) = match old.count() {
                0 => (
                    "what is left of deleted copies".to_owned(),
                    "No review can be read from it.",
                    "Clear",
                ),
                count => (
                    count_of(count, "old copy", "old copies"),
                    "Those reviews can no longer be reopened. Findings, drafts and marks are \
                     kept, and so is the copy of a review that is open or has findings or unsent \
                     text.",
                    "Clear copies",
                ),
            };
            return self.asking_item(Question {
                id: COPIES_ROW.into(),
                title: format!("Clear {what}, {}?", bytes(old.size())),
                about: about.to_owned(),
                yes,
            });
        }
        let found = self.files.found.as_ref();
        let kept = found.map(|found| &found.kept);
        let old = kept.map(Kept::old).unwrap_or_default();
        let is_deleting = self.files.deleting.is_some();
        let there = match kept {
            _ if self.files.deleting.as_deref() == Some(COPIES_ROW) => DELETING.to_owned(),
            None => LOOKING.to_owned(),
            Some(kept) if kept.copies.is_empty() => {
                "None. One is made for each review of uncommitted changes.".to_owned()
            }
            Some(kept) if kept.count() == 0 => {
                let size = bytes(kept.size());
                format!("What is left of deleted copies, {size}.\n{COPIES_FOLDER}")
            }
            Some(kept) => {
                let copies = kept.count();
                let repositories = kept.copies.len();
                let stay = if old.is_empty() {
                    " All are of a review that is open or has findings or unsent text."
                } else {
                    ""
                };
                format!(
                    "{}, {} in {}. Kept in each repository so those reviews can be reopened. \
                     They include untracked files.{stay}\n{COPIES_FOLDER}",
                    count_of(copies, "copy", "copies"),
                    bytes(kept.size()),
                    count_of(repositories, "repository", "repositories"),
                )
            }
        };
        let cleared = self.files.cleared.as_ref();
        let ended = cleared.filter(|it| it.copies > 0 || it.problems.is_empty());
        let ended = ended.map(|it| {
            let size = bytes(it.size);
            match (it.copies, it.size) {
                (0, 0) => "Nothing was deleted: all of it is needed now. ".to_owned(),
                (0, _) => format!("Deleted what was left, {size}. "),
                (copies, _) => format!("Deleted {}, {size}. ", count_of(copies, "copy", "copies")),
            }
        });
        let not_deleted = cleared.iter().flat_map(|it| &it.problems);
        let not_read = kept.iter().flat_map(|kept| &kept.problems);
        let problems: Vec<String> = not_deleted.chain(not_read).cloned().collect();
        let about = About {
            help: format!("{}{there}", ended.unwrap_or_default()),
            problem: (!problems.is_empty()).then(|| problems.join("\n")),
        };
        let this = self.this.clone();
        let row = self.plain_row(COPIES_ROW.into(), about, None, move |_, _, _| {
            let (this, old) = (this.clone(), old.clone());
            Button::new("proofread-copies-clear")
                .small()
                .outline()
                .label("Clear old copies…")
                .disabled(old.is_empty() || is_deleting)
                .on_click(move |_, _, cx| {
                    let asking = Some(Asking::Copies(old.clone()));
                    this.update(cx, |this, cx| {
                        this.ask_about_files(COPIES_ROW.into(), asking, cx);
                    })
                    .ok();
                })
                .into_any_element()
        });
        found_by_page(row)
    }

    fn orphan_item(&self, secrets: &OrphanedSecrets) -> SettingItem {
        let id = orphan_row(&secrets.plugin);
        let asking = Asking::Secrets(secrets.clone());
        if self.files.asking.as_ref() == Some(&asking) {
            return self.asking_item(Question {
                id,
                title: format!("Delete the secrets of {}?", secrets.plugin),
                about: format!(
                    "{} {} deleted from this device.",
                    secrets.keys.join(", "),
                    if secrets.keys.len() == 1 { "is" } else { "are" }
                ),
                yes: "Delete",
            });
        }
        let name = RowName {
            id: id.clone(),
            title: secrets.plugin.clone().into(),
        };
        let about = About {
            help: if self.files.deleting.as_ref() == Some(&id) {
                DELETING.to_owned()
            } else {
                let keys = secrets.keys.join(", ");
                format!("Its folder is gone. Still kept: {keys}.")
            },
            problem: self.problem_in(&id),
        };
        let (this, plugin) = (self.this.clone(), secrets.plugin.clone());
        let is_deleting = self.files.deleting.is_some();
        let row = self.plain_row(name, about, None, move |_, _, _| {
            let (this, id, asking) = (this.clone(), id.clone(), asking.clone());
            Button::new(element_id("proofread-orphan-delete", &plugin))
                .small()
                .outline()
                .label("Delete…")
                .accessibility_label(format!("Delete the secrets of {plugin}…"))
                .disabled(is_deleting)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.ask_about_files(id.clone(), Some(asking.clone()), cx);
                    })
                    .ok();
                })
                .into_any_element()
        });
        found_by_page(row)
    }

    /// Asks in the place of the row it is about.
    fn asking_item(&self, question: Question) -> SettingItem {
        let Question {
            id,
            title,
            about,
            yes,
        } = question;
        let field = self.field(id.clone(), title.clone().into(), about.clone());
        let keywords = [title.clone(), about.clone(), TITLE.to_owned()];
        let (this, row) = (self.this.clone(), id.clone());
        SettingItem::render(move |_, _, _| {
            let (cancel, row) = (this.clone(), row.clone());
            let delete = this.clone();
            field(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().font_medium().child(title.clone()))
                    .child(div().text_size(SMALL).child(about.clone()))
                    .child(
                        div().flex().child(answers(
                            Button::new("proofread-files-question-cancel")
                                .small()
                                .ghost()
                                .label("Cancel")
                                .on_click(move |_, _, cx| {
                                    cancel
                                        .update(cx, |this, cx| {
                                            this.ask_about_files(row.clone(), None, cx);
                                        })
                                        .ok();
                                }),
                            Button::new("proofread-files-question-confirm")
                                .small()
                                .danger()
                                .label(yes)
                                .accessibility_label(title.trim_end_matches('?').to_owned())
                                .on_click(move |_, _, cx| {
                                    delete.update(cx, |this, cx| this.delete_asked(cx)).ok();
                                }),
                        )),
                    ),
            )
        })
        .id(row_id(&id))
        .keywords(keywords)
    }

    fn version_row(&self, version: &str) -> SettingItem {
        let words = "Proofread does not look for updates.";
        let field = self.field(
            VERSION_ROW.into(),
            format!("Proofread {version}").into(),
            words.into(),
        );
        SettingItem::render(move |_, _, _| {
            field(div().max_w(at_base(480.)).text_size(SMALL).child(words))
        })
        .id(row_id(VERSION_ROW))
        .keywords([words, "version", TITLE].map(SharedString::from))
    }
}

/// The page is found by its own name too.
fn found_by_page(mut row: SettingItem) -> SettingItem {
    if let SettingItem::Item { keywords, .. } = &mut row {
        keywords.push(TITLE.into());
    }
    row
}
