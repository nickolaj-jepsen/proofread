//! Opening a repository the reviewer names: a typed path, a visited one, or a
//! folder chosen in the system's dialog.
//!
//! The named folder is read on the background executor before anything in the
//! window changes. Only a folder that opens as a repository replaces what is on
//! screen; any other leaves the window as it was and puts the reason in the
//! repository picker, beside the path, so the next try starts from there.

use std::path::{Path, PathBuf};

use super::*;

/// Said by the repository picker when the system's folder chooser could not
/// be shown, as on a desktop without a file chooser portal.
const FOLDER_CHOOSER_UNAVAILABLE: &str =
    "The system folder chooser is not available. Type the repository's path instead.";

/// The picker's row that asks the system for a folder.
const BROWSE_ACTION: &str = "Browse for a folder…";

/// A repository being checked before it replaces what the window shows.
pub(super) struct OpeningRepository {
    /// The folder being read.
    path: PathBuf,
    _task: Task<()>,
}

/// Where the folder being opened was named.
#[derive(Clone)]
pub(super) enum OpenOrigin {
    /// Typed into the repository picker, which stays open while it is read.
    Typed(String),
    /// Chosen somewhere the picker is not open: a visited row, the dialog.
    Chosen,
}

impl Proofread {
    /// Ask the system for a folder, and open it as a repository.
    ///
    /// Cancelling the dialog changes nothing. A dialog that cannot be shown
    /// opens the repository picker, which says so and takes a typed path.
    pub(super) fn browse_for_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(chosen) = chosen.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match chosen {
                Ok(Some(paths)) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.open_repository_at(path, OpenOrigin::Chosen, window, cx);
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    this.open_picker(PickerKind::Repository, window, cx);
                    if let Some(picker) = &mut this.picker {
                        picker.problem = Some(FOLDER_CHOOSER_UNAVAILABLE.to_owned());
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The repository picker's rows: the repositories visited, most recent
    /// first, then the way to the system's folder dialog.
    pub(super) fn repository_rows(&self, cx: &App) -> Vec<PickerRow> {
        let local = self.local.read(cx);
        let current = local.summary().map(|summary| summary.path().to_path_buf());
        let mut rows: Vec<PickerRow> = local
            .repositories()
            .iter()
            .map(|entry| PickerRow {
                id: format!("proofread-repository/{}", entry.path().display()),
                label: entry.name().to_owned(),
                selected: current.as_deref() == Some(entry.path()),
                hint: None,
                group: None,
                badge: None,
                choice: PickerChoice::Repository(entry.path().to_path_buf()),
            })
            .collect();
        rows.push(PickerRow {
            id: "proofread-repository-browse".to_owned(),
            label: BROWSE_ACTION.to_owned(),
            selected: false,
            hint: None,
            group: None,
            badge: None,
            choice: PickerChoice::Browse,
        });
        rows
    }

    /// The chevron that opens the repository picker.
    pub(super) fn repository_switch_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("proofread-repository-switch")
            .small()
            .ghost()
            .icon(gpui_kit::component::Icon::new(IconName::ChevronDown))
            .accessibility_label("Switch repository")
            .tooltip("Switch repository")
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_picker(PickerKind::Repository, window, cx);
            }))
    }

    /// The words the title bar shows while a named folder is being read.
    pub(super) fn opening_repository_label(&self) -> Option<String> {
        self.opening_repository
            .as_ref()
            .map(|opening| format!("Opening {}…", display_name(&opening.path)))
    }

    /// Open the path typed into the repository picker.
    ///
    /// The picker stays open while the folder is read, so a path that is not a
    /// repository is answered beside the text that was typed.
    pub(super) fn open_typed_repository(
        &mut self,
        typed: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = typed.trim().to_owned();
        if typed.is_empty() {
            return;
        }
        if let Some(picker) = &mut self.picker {
            picker.problem = None;
            picker
                .command
                .update(cx, |state, cx| state.set_loading(true, window, cx));
        }
        let path = expand_home(&typed);
        self.open_repository_at(path, OpenOrigin::Typed(typed), window, cx);
    }

    /// Read `path` on the background executor, and open it only if it is a
    /// repository.
    pub(super) fn open_repository_at(
        &mut self,
        path: PathBuf,
        origin: OpenOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read = path.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_spawn(async move { proofread_git::open(&read) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.finish_opening_repository(opened, origin, window, cx);
            })
            .ok();
        });
        self.opening_repository = Some(OpeningRepository { path, _task: task });
        cx.notify();
    }

    /// Open the repository that was read, or say why it could not be.
    fn finish_opening_repository(
        &mut self,
        opened: proofread_git::RepositoryOpen,
        origin: OpenOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(opening) = self.opening_repository.take() else {
            return;
        };
        let typed_picker = self
            .picker
            .as_ref()
            .filter(|picker| picker.kind == PickerKind::Repository)
            .map(|picker| picker.command.clone());
        if let Some(command) = &typed_picker {
            command.update(cx, |state, cx| state.set_loading(false, window, cx));
        }
        let problem = match opened {
            // The reason names the folder once: the adapter's own words do
            // when the folder is not a repository, and a repository whose
            // `HEAD` cannot be read is named here.
            proofread_git::RepositoryOpen::Unusable { problem, .. }
                if problem.contains(&opening.path.display().to_string()) =>
            {
                problem
            }
            proofread_git::RepositoryOpen::Unusable { problem, .. } => {
                format!("{} could not be opened: {problem}", opening.path.display())
            }
            _ => {
                if typed_picker.is_some() {
                    self.picker = None;
                    window.close_dialog(cx);
                }
                self.choose_repository(opening.path, cx);
                return;
            }
        };
        if typed_picker.is_none() {
            self.open_picker(PickerKind::Repository, window, cx);
            if let (OpenOrigin::Typed(typed), Some(picker)) = (&origin, &self.picker) {
                let typed = typed.clone();
                picker
                    .command
                    .update(cx, |state, cx| state.set_query(typed, window, cx));
            }
        }
        if let Some(picker) = &mut self.picker {
            picker.problem = Some(problem);
        }
        window.refresh();
        cx.notify();
    }
}

/// The folder a typed path names, with a leading `~` read as the home folder.
fn expand_home(typed: &str) -> PathBuf {
    let home = || std::env::home_dir().filter(|home| !home.as_os_str().is_empty());
    match typed.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| PathBuf::from(typed)),
        Some(rest) if rest.starts_with('/') => match home() {
            Some(home) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(typed),
        },
        _ => Path::new(typed).to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::expand_home;

    #[test]
    fn a_leading_tilde_names_the_home_folder() {
        let home = std::env::home_dir().expect("a home folder");
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~/dev/proofread"), home.join("dev/proofread"));
        assert_eq!(expand_home("~//dev"), home.join("dev"));
    }

    #[test]
    fn other_paths_are_read_as_typed() {
        assert_eq!(expand_home("/srv/repo").to_str(), Some("/srv/repo"));
        assert_eq!(expand_home("relative/repo").to_str(), Some("relative/repo"));
        // `~user` names another account's folder, which is not guessed.
        assert_eq!(expand_home("~ada/repo").to_str(), Some("~ada/repo"));
        assert_eq!(expand_home("a/~/b").to_str(), Some("a/~/b"));
    }
}
