use std::path::{Path, PathBuf};

use super::*;
use crate::host::RepositoryLocation;

const FOLDER_CHOOSER_UNAVAILABLE: &str =
    "The system folder chooser is not available. Type the repository's path instead.";

const BROWSE_ACTION: &str = "Browse for a folder…";

pub(super) const REMOTE_ACTION: &str = "Remote repository…";

const EMPTY_STATE_VISITED: usize = 5;

pub(super) struct OpeningRepository {
    location: RepositoryLocation,
    setting_up: bool,
    _task: Task<()>,
}

#[derive(Clone)]
pub(super) enum OpenOrigin {
    Typed(String),
    Chosen,
    Form,
}

impl Proofread {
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
                Err(_) => this.after_settings(window, cx, |this, window, cx| {
                    this.open_picker(PickerKind::Repository, window, cx);
                    if let Some(picker) = &mut this.picker {
                        picker.problem = Some(FOLDER_CHOOSER_UNAVAILABLE.to_owned());
                    }
                    cx.notify();
                }),
            })
            .ok();
        })
        .detach();
    }

    /// What was found at a typed path that is not itself a repository.
    pub(super) fn nearby_rows(&self) -> Vec<PickerRow> {
        let nearby = self
            .picker
            .as_ref()
            .and_then(|picker| picker.nearby.as_ref());
        match nearby {
            Some((proofread_git::Nearby::Inside(repository), typed)) => {
                vec![nearby_row(repository, typed, NEARBY_INSIDE, true)]
            }
            Some((proofread_git::Nearby::Holds(repositories), typed)) => repositories
                .iter()
                .map(|repository| nearby_row(repository, typed, NEARBY_HELD, false))
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(super) fn repository_rows(&self, cx: &App) -> Vec<PickerRow> {
        let local = self.local.read(cx);
        let current = local
            .summary()
            .map(|summary| (summary.path().to_path_buf(), local.host().alias().cloned()));
        let mut rows: Vec<PickerRow> = local
            .repositories()
            .iter()
            .filter_map(|entry| {
                let location = known_location(entry)?;
                Some(PickerRow {
                    id: format!("proofread-repository/{}", location.display()),
                    label: entry.name().to_owned(),
                    selected: current.as_ref().is_some_and(|(path, alias)| {
                        path == entry.path() && alias.as_ref().map(|a| a.as_str()) == entry.host()
                    }),
                    hint: entry.host().map(|_| location.display()),
                    group: Some(REPOSITORIES),
                    badge: None,
                    choice: PickerChoice::Repository(location),
                })
            })
            .collect();
        let chooser_failed = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.problem.as_deref() == Some(FOLDER_CHOOSER_UNAVAILABLE));
        rows.push(PickerRow {
            id: "proofread-repository-remote".to_owned(),
            label: REMOTE_ACTION.to_owned(),
            selected: false,
            hint: None,
            group: Some(REPOSITORIES),
            badge: None,
            choice: PickerChoice::Remote,
        });
        if !chooser_failed {
            rows.push(PickerRow {
                id: "proofread-repository-browse".to_owned(),
                label: BROWSE_ACTION.to_owned(),
                selected: false,
                hint: None,
                group: Some(REPOSITORIES),
                badge: None,
                choice: PickerChoice::Browse,
            });
        }
        rows
    }

    pub(super) fn render_visited_repositories(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let visited: Vec<(String, RepositoryLocation)> = self
            .local
            .read(cx)
            .repositories()
            .iter()
            .filter_map(|entry| {
                let location = known_location(entry)?;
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
            // The panes keep their Tab order, and Ctrl+Shift+O reaches the same
            // repositories from the keyboard.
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

    pub(super) fn opening_repository_label(&self) -> Option<String> {
        self.opening_repository
            .as_ref()
            .map(|opening| format!("Opening {}…", display_name(opening.location.path())))
    }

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
        if typed.starts_with("https://") || typed.starts_with("http://") {
            self.submit_pull_request(typed, window, cx);
            return;
        }
        let remote = typed_remote(&typed);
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

    pub(super) fn open_repository_at(
        &mut self,
        path: PathBuf,
        origin: OpenOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_location_at(RepositoryLocation::Local(path), origin, window, cx);
    }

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
                    this.after_settings(window, cx, |this, window, cx| {
                        this.finish_opening_repository(opened, None, origin, window, cx);
                    });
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
                    let nearby = matches!(opened, proofread_git::RepositoryOpen::Unusable { .. })
                        .then(|| host.nearby(&read))
                        .flatten();
                    (opened, nearby)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.after_settings(window, cx, |this, window, cx| {
                    this.finish_opening_repository(opened, nearby, origin, window, cx);
                });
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

    /// What a later `proofread` command named. The repository already open keeps the review and
    /// the place in it.
    pub(crate) fn open_arrival(
        &mut self,
        location: RepositoryLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let local = self.local.read(cx);
        let is_open = local
            .summary()
            .is_some_and(|summary| summary.path() == location.path())
            && local.host().alias().map(|alias| alias.as_str()) == location.host();
        if is_open {
            self.opening_repository = None;
            cx.notify();
            return;
        }
        self.open_location_at(location, OpenOrigin::Chosen, window, cx);
    }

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
            .filter(|picker| picker.kind.lists_places())
            .map(|picker| picker.command.clone());
        if let Some(command) = &typed_picker {
            command.update(cx, |state, cx| state.set_loading(false, window, cx));
        }
        let problem = match opened {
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
            picker.nearby = nearby.map(|nearby| (nearby, typed));
        }
        window.refresh();
        cx.notify();
    }
}

const REPOSITORIES: &str = "Repositories";

const NEARBY_INSIDE: &str = "Enclosing repository";

const NEARBY_HELD: &str = "In this folder";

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

pub(super) fn expand_home(typed: &str) -> PathBuf {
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
