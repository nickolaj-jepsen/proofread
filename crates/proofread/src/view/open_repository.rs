//! Opening a repository the reviewer names: a typed path, a visited one, or a
//! folder chosen in the system's dialog.
//!
//! The named folder is read on the background executor before anything in the
//! window changes. Only a folder that opens as a repository replaces what is on
//! screen; any other leaves the window as it was and puts the reason in the
//! repository picker, beside the path, so the next try starts from there.

use std::path::{Path, PathBuf};

use super::*;
use crate::host::RepositoryLocation;

/// Said by the repository picker when the system's folder chooser could not
/// be shown, as on a desktop without a file chooser portal.
const FOLDER_CHOOSER_UNAVAILABLE: &str =
    "The system folder chooser is not available. Type the repository's path instead.";

/// The picker's row that asks the system for a folder.
const BROWSE_ACTION: &str = "Browse for a folder…";

/// The picker's row, and the empty state's button, that ask for a host and a
/// path on it.
pub(super) const REMOTE_ACTION: &str = "Remote repository…";

/// How many visited repositories the window with nothing open lists.
const EMPTY_STATE_VISITED: usize = 5;

/// A repository being checked before it replaces what the window shows.
pub(super) struct OpeningRepository {
    /// The repository being read.
    location: RepositoryLocation,
    /// Whether its host is being set up first, as when its helper is
    /// installed.
    setting_up: bool,
    _task: Task<()>,
}

/// Where the folder being opened was named.
#[derive(Clone)]
pub(super) enum OpenOrigin {
    /// Typed into the repository picker, which stays open while it is read.
    Typed(String),
    /// Chosen somewhere the picker is not open: a visited row, the dialog.
    Chosen,
    /// Entered in the remote repository form, which answers beside its fields.
    Form,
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

    /// The repository picker's rows: the repositories offered for a folder
    /// that did not open, then those visited, most recent first, then the way
    /// to the system's folder dialog.
    pub(super) fn repository_rows(&self, cx: &App) -> Vec<PickerRow> {
        let local = self.local.read(cx);
        let current = local
            .summary()
            .map(|summary| (summary.path().to_path_buf(), local.host().alias().cloned()));
        let nearby = self
            .picker
            .as_ref()
            .and_then(|picker| picker.nearby.as_ref());
        let mut rows: Vec<PickerRow> = match nearby {
            Some((proofread_git::Nearby::Inside(repository), typed)) => {
                vec![nearby_row(repository, typed, NEARBY_INSIDE, true)]
            }
            Some((proofread_git::Nearby::Holds(repositories), typed)) => repositories
                .iter()
                .map(|repository| nearby_row(repository, typed, NEARBY_HELD, false))
                .collect(),
            _ => Vec::new(),
        };
        // Headings say which list is which only when there are two.
        let visited = (!rows.is_empty()).then_some("Visited");
        rows.extend(local.repositories().iter().filter_map(|entry| {
            let location = known_location(entry)?;
            Some(PickerRow {
                id: format!("proofread-repository/{}", location.display()),
                label: entry.name().to_owned(),
                selected: current.as_ref().is_some_and(|(path, alias)| {
                    path == entry.path() && alias.as_ref().map(|a| a.as_str()) == entry.host()
                }),
                // A repository on another host says where it is.
                hint: entry.host().map(|_| location.display()),
                group: visited,
                badge: None,
                choice: PickerChoice::Repository(location),
            })
        }));
        // A dialog the system just failed to show is not offered again.
        let chooser_failed = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.problem.as_deref() == Some(FOLDER_CHOOSER_UNAVAILABLE));
        rows.push(PickerRow {
            id: "proofread-repository-remote".to_owned(),
            label: REMOTE_ACTION.to_owned(),
            selected: false,
            hint: None,
            group: None,
            badge: None,
            choice: PickerChoice::Remote,
        });
        if !chooser_failed {
            rows.push(PickerRow {
                id: "proofread-repository-browse".to_owned(),
                label: BROWSE_ACTION.to_owned(),
                selected: false,
                hint: None,
                group: None,
                badge: None,
                choice: PickerChoice::Browse,
            });
        }
        rows
    }

    /// The repositories visited most recently, each opened with one click, for
    /// the window with nothing open. `None` when none was visited.
    pub(super) fn render_visited_repositories(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let visited: Vec<(String, RepositoryLocation)> = self
            .local
            .read(cx)
            .repositories()
            .iter()
            .filter_map(|entry| {
                let location = known_location(entry)?;
                // A repository on another host is told apart by its host.
                let name = match entry.host() {
                    Some(host) => format!("{} · {host}", entry.name()),
                    None => entry.name().to_owned(),
                };
                Some((name, location))
            })
            .take(EMPTY_STATE_VISITED)
            .collect();
        if visited.is_empty() {
            return None;
        }
        let rows = visited.into_iter().map(|(name, location)| {
            let shown = location.display();
            Button::new(gpui_kit::ElementId::Name(
                format!("proofread-empty-visited/{shown}").into(),
            ))
            .ghost()
            .small()
            // As the buttons above: the panes keep their Tab order, and
            // Ctrl+Shift+O reaches the same repositories from the keyboard.
            .tab_stop(false)
            .label(name.clone())
            .accessibility_label(format!("Open {name} · {shown}"))
            .tooltip(shown)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.open_location_at(location.clone(), OpenOrigin::Chosen, window, cx);
            }))
        });
        Some(
            gpui_kit::base::v_flex()
                .id("proofread-empty-visited")
                .test_support()
                .items_center()
                .gap_0p5()
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .text_color(cx.theme().muted_foreground)
                        .child("Visited"),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    /// The chevron that opens the repository picker.
    pub(super) fn repository_switch_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("proofread-repository-switch")
            .ghost()
            .icon(gpui_kit::component::Icon::new(IconName::ChevronDown))
            .accessibility_label("Switch repository")
            .tooltip("Switch repository")
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_picker(PickerKind::Repository, window, cx);
            }))
    }

    /// The host being set up before the repository opening on it can be
    /// read: by the open checking a named repository, or by the open itself.
    pub(super) fn host_setting_up(&self, cx: &App) -> Option<String> {
        if let Some(opening) = &self.opening_repository
            && opening.setting_up
        {
            return opening.location.host().map(str::to_owned);
        }
        self.local
            .read(cx)
            .setting_up()
            .map(|alias| alias.as_str().to_owned())
    }

    /// The words the title bar shows while a named folder is being read.
    pub(super) fn opening_repository_label(&self) -> Option<String> {
        self.opening_repository
            .as_ref()
            .map(|opening| format!("Opening {}…", display_name(opening.location.path())))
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
        let remote = typed_remote(&typed);
        // An address that cannot be used is answered at once, beside what was
        // typed, and nothing is read.
        if let Some(Err(problem)) = &remote {
            if let Some(picker) = &mut self.picker {
                picker.problem = Some(format!("{typed} could not be opened: {problem}."));
                picker.nearby = None;
            }
            window.refresh();
            cx.notify();
            return;
        }
        if let Some(picker) = &mut self.picker {
            picker.problem = None;
            picker.nearby = None;
            picker
                .command
                .update(cx, |state, cx| state.set_loading(true, window, cx));
        }
        match remote {
            Some(Ok(remote)) => {
                let location = RepositoryLocation::Remote(remote);
                self.open_location_at(location, OpenOrigin::Typed(typed), window, cx);
            }
            _ => {
                let path = expand_home(&typed);
                self.open_repository_at(path, OpenOrigin::Typed(typed), window, cx);
            }
        }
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
        self.open_location_at(RepositoryLocation::Local(path), origin, window, cx);
    }

    /// Read `location` on the background executor, on its own host, and open
    /// it only if it is a repository.
    pub(super) fn open_location_at(
        &mut self,
        location: RepositoryLocation,
        origin: OpenOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read = location.path().to_path_buf();
        let host = self.local.read(cx).host_of(&location);
        if host.is_remote() {
            // A remote folder has no neighbours to offer, and its open runs on
            // a thread of its own, which says when the host is set up first.
            let task = cx.spawn_in(window, async move |this, cx| {
                let opened = host
                    .open_on_thread(read, || {
                        this.update(cx, |this, cx| {
                            if let Some(opening) = &mut this.opening_repository {
                                opening.setting_up = true;
                            }
                            cx.notify();
                        })
                        .is_ok()
                    })
                    .await;
                let Some(opened) = opened else { return };
                this.update_in(cx, |this, window, cx| {
                    this.finish_opening_repository(opened, None, origin, window, cx);
                })
                .ok();
            });
            self.opening_repository = Some(OpeningRepository {
                location,
                setting_up: false,
                _task: task,
            });
            cx.notify();
            return;
        }
        let task = cx.spawn_in(window, async move |this, cx| {
            let (opened, nearby) = cx
                .background_spawn(async move {
                    let opened = host.open(&read);
                    // Neighbours are looked for only when they are offered.
                    let nearby = matches!(opened, proofread_git::RepositoryOpen::Unusable { .. })
                        .then(|| host.nearby(&read))
                        .flatten();
                    (opened, nearby)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.finish_opening_repository(opened, nearby, origin, window, cx);
            })
            .ok();
        });
        self.opening_repository = Some(OpeningRepository {
            location,
            setting_up: false,
            _task: task,
        });
        cx.notify();
    }

    /// Open the repository that was read, or say why it could not be.
    fn finish_opening_repository(
        &mut self,
        opened: proofread_git::RepositoryOpen,
        nearby: Option<proofread_git::Nearby>,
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
            // `HEAD` cannot be read is named here. A folder with repositories
            // near it is named by its own name (its path is the field above,
            // or was just chosen), and the repositories are listed under it,
            // each with its path.
            proofread_git::RepositoryOpen::Unusable { .. } if nearby.is_some() => {
                let folder = display_name(opening.location.path());
                match &nearby {
                    Some(proofread_git::Nearby::Inside(repository)) => format!(
                        "{folder} is not a repository; it is inside {}.",
                        repository.name()
                    ),
                    Some(proofread_git::Nearby::Holds(repositories)) => match repositories.len() {
                        1 => format!("{folder} is not a repository; it holds 1 repository."),
                        held => {
                            format!("{folder} is not a repository; it holds {held} repositories.")
                        }
                    },
                    _ => format!("{folder} is not a repository."),
                }
            }
            proofread_git::RepositoryOpen::Unusable { problem, .. }
                if problem.contains(&opening.location.path().display().to_string()) =>
            {
                problem
            }
            proofread_git::RepositoryOpen::Unusable { problem, .. } => {
                format!(
                    "{} could not be opened: {problem}",
                    opening.location.display()
                )
            }
            _ => {
                // A repository that opened is still a navigation: the words in
                // an open editor reach their draft before the workspace leaves
                // the review they belong to. A write that fails keeps the
                // review, its editor and its focus as they are, and the
                // repository is not entered. The picker the path was typed in
                // goes with it: the editor behind that dialog is what the
                // reviewer must get back to.
                if self.keep_composer_words_for_navigation(cx).is_err() {
                    // The editor the words stayed in is behind whichever
                    // dialog named the repository: the picker or the remote
                    // form goes, so the reviewer is back in the text they
                    // could not keep instead of typing into a field under a
                    // dialog that is still opening.
                    if self.picker.is_some() {
                        self.picker = None;
                        window.close_dialog(cx);
                    }
                    if self.remote.take().is_some() {
                        window.close_dialog(cx);
                    }
                    self.focus_composer(window, cx);
                    cx.notify();
                    return;
                }
                if typed_picker.is_some() {
                    self.picker = None;
                    window.close_dialog(cx);
                }
                if self.remote.take().is_some() {
                    window.close_dialog(cx);
                }
                self.choose_repository(opening.location, window, cx);
                return;
            }
        };
        if matches!(origin, OpenOrigin::Form) && self.remote.is_some() {
            self.remote_form_failed(problem, window, cx);
            return;
        }
        if typed_picker.is_none() {
            self.open_picker(PickerKind::Repository, window, cx);
            if let (OpenOrigin::Typed(typed), Some(picker)) = (&origin, &self.picker) {
                let typed = typed.clone();
                picker
                    .command
                    .update(cx, |state, cx| state.set_query(typed, window, cx));
            }
        }
        let typed = match origin {
            OpenOrigin::Typed(typed) => typed,
            OpenOrigin::Chosen | OpenOrigin::Form => String::new(),
        };
        if let Some(picker) = &mut self.picker {
            picker.problem = Some(problem);
            // Listed first, the first repository offered is the row the
            // picker highlights, so Enter opens it.
            picker.nearby = nearby.map(|nearby| (nearby, typed));
        }
        window.refresh();
        cx.notify();
    }
}

/// The heading over the repository a folder lies inside.
const NEARBY_INSIDE: &str = "Enclosing repository";

/// The heading over the repositories a folder holds.
const NEARBY_HELD: &str = "In this folder";

/// A repository offered in place of a folder that did not open. It stays
/// listed under the text that named the folder.
fn nearby_row(
    repository: &proofread_git::NearbyRepository,
    typed: &str,
    group: &'static str,
    inside: bool,
) -> PickerRow {
    let path = repository.path().display().to_string();
    PickerRow {
        id: format!("proofread-repository-nearby/{path}"),
        label: if inside {
            format!("Open {}", repository.name())
        } else {
            repository.name().to_owned()
        },
        selected: false,
        hint: Some(path),
        group: Some(group),
        badge: None,
        choice: PickerChoice::Nearby {
            path: repository.path().to_path_buf(),
            typed: typed.to_owned(),
        },
    }
}

/// The remote address a typed path is, when it is one: `ssh://<alias>/<path>`
/// always, and `<alias>:/<path>` unless a folder of that name is here. `None`
/// for a local path. An address that cannot be used says why, so it is never
/// read as a local path or handed on.
fn typed_remote(
    typed: &str,
) -> Option<Result<proofread_remote_client::RemoteLocation, proofread_remote_client::AddressProblem>>
{
    let parsed = proofread_remote_client::RemoteLocation::parse(typed)?;
    if !typed.starts_with("ssh://") && expand_home(typed).exists() {
        return None;
    }
    Some(parsed)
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

/// Where a visited repository is, on this machine or the host it was visited
/// on. An entry whose identity and host disagree is not offered.
fn known_location(
    entry: &proofread_repository_session::KnownRepository,
) -> Option<RepositoryLocation> {
    RepositoryLocation::saved(entry.repository(), entry.host(), entry.path())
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
