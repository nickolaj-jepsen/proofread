//! The language servers that all windows ask, and the folder of what is copied
//! and fetched for them.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::{App, Global};
use proofread_extensions::{DirectoryKind, Platform, app_directory};
use proofread_language::Languages;

type Fetch = dyn Fn(&Path, &str, &[&str], &AtomicBool) -> Result<(), String> + Send + Sync;

#[derive(Clone)]
pub(crate) struct CodeService {
    pub(crate) languages: Languages,
    cache: PathBuf,
    fetch: Arc<Fetch>,
}

impl Global for CodeService {}

/// In place of the servers, the cache folder and Git's fetch from an address.
#[doc(hidden)]
pub fn set_code_service(
    languages: Languages,
    cache: PathBuf,
    fetch: impl Fn(&Path, &str, &[&str], &AtomicBool) -> Result<(), String> + Send + Sync + 'static,
    cx: &mut App,
) {
    cx.set_global(CodeService {
        languages,
        cache,
        fetch: Arc::new(fetch),
    });
}

/// `None` where this computer names no folder for what can be deleted.
pub(crate) fn service(cx: &mut App) -> Option<CodeService> {
    if let Some(service) = cx.try_global::<CodeService>() {
        return Some(service.clone());
    }
    let cache = cache_directory(Platform::current(), &|name| std::env::var_os(name))?;
    let environment = crate::editor::environment(cx).as_ref().clone();
    let service = CodeService {
        languages: Languages::new(cache.clone(), environment),
        cache,
        fetch: Arc::new(|store, address, commits, cancel| {
            proofread_git::fetch_revisions(store, address, commits, cancel)
                .map_err(|problem| problem.message().to_owned())
        }),
    };
    cx.set_global(service.clone());
    // The last one that holds the servers waits for them to be gone.
    cx.on_app_quit(|cx| {
        if cx.has_global::<CodeService>() {
            drop(cx.remove_global::<CodeService>());
        }
        std::future::ready(())
    })
    .detach();
    Some(service)
}

/// The servers, when any question was asked yet.
pub(crate) fn started(cx: &App) -> Option<Languages> {
    let service = cx.try_global::<CodeService>()?;
    Some(service.languages.clone())
}

fn cache_directory(
    platform: Platform,
    lookup: &dyn Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let absolute = |name: &str| {
        let path = PathBuf::from(lookup(name)?);
        path.is_absolute().then_some(path)
    };
    let unix = |under_home: &str| {
        let folder =
            absolute("XDG_CACHE_HOME").or_else(|| Some(absolute("HOME")?.join(under_home)));
        Some(folder?.join("proofread"))
    };
    match platform {
        Platform::Unix => unix(".cache"),
        Platform::MacOs => unix("Library/Caches"),
        Platform::Windows => {
            let state = app_directory(platform, DirectoryKind::State, lookup)?;
            let beside = state.to_str()?.strip_suffix("state")?;
            Some(PathBuf::from(format!("{beside}cache")))
        }
    }
}

impl CodeService {
    /// Git tells a server which commits the store it fetches into has, so each
    /// repository has a store of its own.
    pub(crate) fn store_of(&self, repository: &str) -> PathBuf {
        let address = repository.trim_start_matches("https://");
        let mut store = self.cache.join("pulls");
        store.extend(address.split('/').map(folder_name));
        store.as_mut_os_string().push(".git");
        store
    }

    /// Those commits that the store has are not fetched again, but kept.
    pub(crate) fn fetch(
        &self,
        store: &Path,
        address: &str,
        commit: &str,
        stopped: &AtomicBool,
    ) -> Result<(), String> {
        (self.fetch)(store, address, &[commit], stopped)
    }
}

/// Two addresses never become one, nor on a disk that does not tell capitals
/// apart, and none leads out of the folder.
fn folder_name(part: &str) -> String {
    let of = |(at, byte): (usize, u8)| match byte {
        b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => char::from(byte).to_string(),
        b'.' if at > 0 => ".".to_owned(),
        byte => format!("%{byte:02x}"),
    };
    part.bytes().enumerate().map(of).collect()
}

/// Stops the work it was given to when nothing waits for that any more.
pub(crate) struct Stop(pub(crate) Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(platform: Platform, variables: &[(&str, &str)]) -> Option<String> {
        let lookup = |name: &str| {
            let found = variables.iter().find(|(held, _)| *held == name)?;
            Some(OsString::from(found.1))
        };
        Some(cache_directory(platform, &lookup)?.display().to_string())
    }

    #[test]
    fn each_platform_has_its_own_folder_for_what_can_be_deleted() {
        let home = ("HOME", "/home/r");
        for (platform, variables, folder) in [
            (Platform::Unix, vec![home], Some("/home/r/.cache/proofread")),
            (
                Platform::Unix,
                vec![home, ("XDG_CACHE_HOME", "/x/cache")],
                Some("/x/cache/proofread"),
            ),
            (
                Platform::Unix,
                vec![home, ("XDG_CACHE_HOME", "cache")],
                Some("/home/r/.cache/proofread"),
            ),
            (Platform::Unix, vec![("HOME", "")], None),
            (
                Platform::MacOs,
                vec![home],
                Some("/home/r/Library/Caches/proofread"),
            ),
            (
                Platform::Windows,
                vec![("LOCALAPPDATA", r"C:\Users\r\AppData\Local")],
                Some(r"C:\Users\r\AppData\Local\proofread\cache"),
            ),
        ] {
            // Windows does not take `/home/r` for an absolute path.
            if cfg!(windows) && platform != Platform::Windows {
                continue;
            }
            assert_eq!(cache(platform, &variables).as_deref(), folder);
        }
    }

    #[test]
    fn no_two_repositories_share_a_store() {
        let languages = Languages::answered_by(
            |_| unreachable!("nothing is asked"),
            |_| unreachable!("nothing is read"),
        );
        let service = CodeService {
            languages,
            cache: PathBuf::from("/c"),
            fetch: Arc::new(|_, _, _, _| Ok(())),
        };
        let addresses = [
            "https://github.com/octo/proofread",
            "https://github.com/octo_proofread",
            "https://github.com/Octo/proofread",
            "https://github.com/octo/../proofread",
        ];
        let stores: std::collections::BTreeSet<_> =
            addresses.iter().map(|it| service.store_of(it)).collect();
        assert_eq!(stores.len(), addresses.len());
        for store in stores {
            let inside = store.strip_prefix("/c/pulls").expect("in the folder");
            let is_plain = |part| matches!(part, std::path::Component::Normal(_));
            assert!(inside.components().all(is_plain), "{store:?}");
        }
    }
}
