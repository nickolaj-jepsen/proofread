//! Where each platform keeps the per-user files Proofread owns.
//!
//! One decision, made as a pure function of the platform and an environment
//! lookup, so every platform's rule is tested on any host. The state directory
//! holds the private work (drafts, coverage, replies, publication records) and
//! the data directory holds the connected account and plugin storage. Neither
//! ever falls back to a temporary or working directory: when no per-user
//! location can be named, the answer is `None` and the host says so.
//!
//! | Platform | State | Data |
//! | --- | --- | --- |
//! | Linux, other Unix | `$XDG_STATE_HOME/proofread`, else `$HOME/.local/state/proofread` | `$XDG_DATA_HOME/proofread`, else `$HOME/.local/share/proofread` |
//! | macOS | the XDG variable when set, else `$HOME/Library/Application Support/proofread/state` | likewise, `.../proofread/data` |
//! | Windows | `%LOCALAPPDATA%\proofread\state` (else `%APPDATA%`, else `%USERPROFILE%\AppData\Local`) | `...\proofread\data` |

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The platform whose conventions pick the directories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// Linux and every other Unix without its own convention.
    Unix,
    /// macOS.
    MacOs,
    /// Windows.
    Windows,
}

impl Platform {
    /// The platform this build runs on.
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Unix
        }
    }
}

/// What the per-user directory holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Private review work.
    State,
    /// The account and plugin storage.
    Data,
}

/// The directory Proofread owns for `kind`, from `lookup` (an environment
/// variable reader), or nothing when the host names no absolute per-user home.
pub fn app_directory(
    platform: Platform,
    kind: Kind,
    lookup: &dyn Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let (xdg, unix_fallback, leaf) = match kind {
        Kind::State => ("XDG_STATE_HOME", ".local/state", "state"),
        Kind::Data => ("XDG_DATA_HOME", ".local/share", "data"),
    };
    let value = |name: &str| lookup(name).filter(|value| !value.is_empty());

    if platform == Platform::Windows {
        let base = ["LOCALAPPDATA", "APPDATA"]
            .iter()
            .find_map(|name| value(name).and_then(windows_absolute))
            .or_else(|| {
                value("USERPROFILE")
                    .and_then(windows_absolute)
                    .map(|profile| format!("{profile}\\AppData\\Local"))
            })?;
        return Some(PathBuf::from(format!("{base}\\proofread\\{leaf}")));
    }

    let absolute = |name: &str| value(name).filter(|v| Path::new(v).is_absolute());
    if let Some(explicit) = absolute(xdg) {
        return Some(Path::new(&explicit).join("proofread"));
    }
    let home = absolute("HOME")?;
    let home = Path::new(&home);
    Some(match platform {
        Platform::MacOs => home
            .join("Library/Application Support/proofread")
            .join(leaf),
        _ => home.join(unix_fallback).join("proofread"),
    })
}

/// A Windows path as text, only when it is absolute: a drive path or a UNC
/// path, without a trailing separator.
fn windows_absolute(value: OsString) -> Option<String> {
    let text = value.into_string().ok()?;
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    (drive || text.starts_with("\\\\")).then(|| text.trim_end_matches(['\\', '/']).to_owned())
}

/// The directory for this host from the real environment.
pub fn current_app_directory(kind: Kind) -> Option<PathBuf> {
    app_directory(Platform::current(), kind, &|name| std::env::var_os(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(platform: Platform, kind: Kind, vars: &[(&str, &str)]) -> Option<PathBuf> {
        let lookup = |name: &str| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(*value))
        };
        app_directory(platform, kind, &lookup)
    }

    #[test]
    fn each_platform_names_its_own_state_and_data_directories() {
        use Kind::{Data, State};
        use Platform::{MacOs, Unix, Windows};
        type Case<'a> = (Platform, Kind, &'a [(&'a str, &'a str)], Option<&'a str>);
        let cases: &[Case] = &[
            (
                Unix,
                State,
                &[("HOME", "/home/r")],
                Some("/home/r/.local/state/proofread"),
            ),
            (
                Unix,
                Data,
                &[("HOME", "/home/r")],
                Some("/home/r/.local/share/proofread"),
            ),
            (
                Unix,
                State,
                &[("XDG_STATE_HOME", "/x/state"), ("HOME", "/home/r")],
                Some("/x/state/proofread"),
            ),
            (
                Unix,
                Data,
                &[("XDG_DATA_HOME", "/x/data"), ("HOME", "/home/r")],
                Some("/x/data/proofread"),
            ),
            (
                Unix,
                State,
                &[("XDG_STATE_HOME", "rel"), ("HOME", "/home/r")],
                Some("/home/r/.local/state/proofread"),
            ),
            (Unix, State, &[("HOME", "rel")], None),
            (Unix, State, &[("HOME", "")], None),
            (Unix, Data, &[], None),
            (
                MacOs,
                State,
                &[("HOME", "/Users/r")],
                Some("/Users/r/Library/Application Support/proofread/state"),
            ),
            (
                MacOs,
                Data,
                &[("HOME", "/Users/r")],
                Some("/Users/r/Library/Application Support/proofread/data"),
            ),
            (
                MacOs,
                State,
                &[("XDG_STATE_HOME", "/x/state"), ("HOME", "/Users/r")],
                Some("/x/state/proofread"),
            ),
            (MacOs, Data, &[], None),
            (
                Windows,
                State,
                &[("LOCALAPPDATA", "C:\\Users\\r\\AppData\\Local")],
                Some("C:\\Users\\r\\AppData\\Local\\proofread\\state"),
            ),
            (
                Windows,
                Data,
                &[("LOCALAPPDATA", "C:\\Users\\r\\AppData\\Local\\")],
                Some("C:\\Users\\r\\AppData\\Local\\proofread\\data"),
            ),
            (
                Windows,
                State,
                &[("APPDATA", "C:\\Users\\r\\AppData\\Roaming")],
                Some("C:\\Users\\r\\AppData\\Roaming\\proofread\\state"),
            ),
            (
                Windows,
                Data,
                &[("USERPROFILE", "C:\\Users\\r")],
                Some("C:\\Users\\r\\AppData\\Local\\proofread\\data"),
            ),
            (Windows, State, &[("LOCALAPPDATA", "AppData")], None),
            (Windows, State, &[("HOME", "/home/r")], None),
            (Windows, Data, &[], None),
        ];
        for (platform, kind, vars, expected) in cases {
            assert_eq!(
                resolve(*platform, *kind, vars),
                expected.map(PathBuf::from),
                "{platform:?} {kind:?} {vars:?}"
            );
        }
    }
}
