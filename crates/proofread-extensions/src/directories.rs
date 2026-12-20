use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Unix,
    MacOs,
    Windows,
}

impl Platform {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    State,
    Data,
    Config,
}

pub fn app_directory(
    platform: Platform,
    kind: Kind,
    lookup: &dyn Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let (xdg, unix_fallback, leaf) = match kind {
        Kind::State => ("XDG_STATE_HOME", ".local/state", "state"),
        Kind::Data => ("XDG_DATA_HOME", ".local/share", "data"),
        Kind::Config => ("XDG_CONFIG_HOME", ".config", "config"),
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

fn windows_absolute(value: OsString) -> Option<String> {
    let text = value.into_string().ok()?;
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    (drive || text.starts_with("\\\\")).then(|| text.trim_end_matches(['\\', '/']).to_owned())
}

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
    fn each_platform_names_its_own_directories() {
        use Kind::{Config, Data, State};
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
            (
                Unix,
                Config,
                &[("HOME", "/home/r")],
                Some("/home/r/.config/proofread"),
            ),
            (
                Unix,
                Config,
                &[("XDG_CONFIG_HOME", "/x/config"), ("HOME", "/home/r")],
                Some("/x/config/proofread"),
            ),
            (
                Unix,
                Config,
                &[("XDG_CONFIG_HOME", "rel"), ("HOME", "/home/r")],
                Some("/home/r/.config/proofread"),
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
                MacOs,
                Config,
                &[("HOME", "/Users/r")],
                Some("/Users/r/Library/Application Support/proofread/config"),
            ),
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
            (
                Windows,
                Config,
                &[("LOCALAPPDATA", "C:\\Users\\r\\AppData\\Local")],
                Some("C:\\Users\\r\\AppData\\Local\\proofread\\config"),
            ),
            (Windows, State, &[("LOCALAPPDATA", "AppData")], None),
            (Windows, State, &[("HOME", "/home/r")], None),
            (Windows, Data, &[], None),
        ];
        for (platform, kind, vars, expected) in cases {
            // Windows does not take `/home/r` for an absolute path.
            if cfg!(windows) && *platform != Windows {
                continue;
            }
            assert_eq!(
                resolve(*platform, *kind, vars),
                expected.map(PathBuf::from),
                "{platform:?} {kind:?} {vars:?}"
            );
        }
    }
}
