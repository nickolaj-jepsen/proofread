use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};

/// `nix/session-environment.sh` writes these in the wrapper of the package,
/// before it changes a variable: empty for one that was not set, else `=` and
/// its value.
const KEPT: &str = "PROOFREAD_SESSION_";

/// The environment as it was before the package's wrapper changed it for
/// Proofread alone. Its libraries, fonts and data would break another program,
/// or show in it.
pub fn session_environment(
    current: impl IntoIterator<Item = (OsString, OsString)>,
) -> BTreeMap<OsString, OsString> {
    let mut environment: BTreeMap<OsString, OsString> = current.into_iter().collect();
    let kept: Vec<(OsString, String)> = environment
        .keys()
        .filter_map(|name| {
            let changed = name.to_str()?.strip_prefix(KEPT)?;
            Some((name.clone(), changed.to_owned()))
        })
        .collect();
    for (name, changed) in kept {
        let value = environment.remove(&name).expect("it was just listed");
        if value.is_empty() {
            environment.remove(&OsString::from(changed));
        } else if let Some(value) = without_sign(&value) {
            environment.insert(changed.into(), value);
        }
    }
    environment
}

/// A variable of `environment`. Windows does not tell `Path` from `PATH`, and
/// calls it the first.
pub fn variable<'a>(
    environment: &'a BTreeMap<OsString, OsString>,
    name: &str,
) -> Option<&'a OsStr> {
    named(environment, name, cfg!(windows))
}

fn named<'a>(
    environment: &'a BTreeMap<OsString, OsString>,
    name: &str,
    any_case: bool,
) -> Option<&'a OsStr> {
    let exact = environment.get(OsStr::new(name));
    let other_case = || {
        let same = |known: &&OsString| {
            known
                .to_str()
                .is_some_and(|it| it.eq_ignore_ascii_case(name))
        };
        environment
            .keys()
            .find(same)
            .and_then(|known| environment.get(known))
    };
    exact
        .or_else(|| any_case.then(other_case).flatten())
        .map(OsString::as_os_str)
}

#[cfg(unix)]
fn without_sign(value: &OsString) -> Option<OsString> {
    use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
    let value = value.as_bytes().strip_prefix(b"=")?;
    Some(OsString::from_vec(value.to_vec()))
}

#[cfg(not(unix))]
fn without_sign(value: &OsString) -> Option<OsString> {
    value.to_str()?.strip_prefix('=').map(OsString::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    const WRAPPER: &str = include_str!("../../../nix/session-environment.sh");
    #[cfg(unix)]
    const FLAKE: &str = include_str!("../../../flake.nix");

    fn environment(pairs: &[(&str, &str)]) -> BTreeMap<OsString, OsString> {
        let pairs = pairs.iter();
        pairs
            .map(|(name, value)| (name.into(), value.into()))
            .collect()
    }

    #[test]
    fn what_the_wrapper_changed_is_as_it_was() {
        let current = environment(&[
            ("HOME", "/home/someone"),
            ("LD_LIBRARY_PATH", "/nix/store/x/lib:/opt/lib"),
            ("PROOFREAD_SESSION_LD_LIBRARY_PATH", "=/opt/lib"),
            ("FONTCONFIG_FILE", "/nix/store/x/fonts.conf"),
            ("PROOFREAD_SESSION_FONTCONFIG_FILE", ""),
            ("XDG_DATA_DIRS", "/nix/store/x/share"),
            ("PROOFREAD_SESSION_XDG_DATA_DIRS", "="),
        ]);
        assert_eq!(
            session_environment(current),
            environment(&[
                ("HOME", "/home/someone"),
                ("LD_LIBRARY_PATH", "/opt/lib"),
                ("XDG_DATA_DIRS", ""),
            ])
        );
    }

    #[test]
    fn windows_finds_a_variable_whatever_its_case() {
        let current = environment(&[("Path", "C:\\bin"), ("HOME", "/home/someone")]);
        assert_eq!(named(&current, "PATH", false), None);
        assert_eq!(named(&current, "PATH", true), Some(OsStr::new("C:\\bin")));
        assert_eq!(
            named(&current, "HOME", false),
            Some(OsStr::new("/home/someone"))
        );
        assert_eq!(named(&current, "USERPROFILE", true), None);
    }

    #[test]
    fn without_the_wrapper_nothing_changes() {
        let current = environment(&[
            ("LD_LIBRARY_PATH", "/opt/lib"),
            ("PROOFREAD_SSH", "/opt/ssh"),
        ]);
        assert_eq!(session_environment(current.clone()), current);
    }

    /// Every variable that the package's wrapper sets or adds to.
    #[cfg(unix)]
    fn changed_by_the_wrapper() -> Vec<&'static str> {
        let words: Vec<&str> = FLAKE.split_whitespace().collect();
        let options = ["--prefix", "--suffix", "--set", "--set-default"];
        let changes = words
            .windows(2)
            .filter(|pair| options.contains(&pair[0].trim_start_matches('"')));
        changes.map(|pair| pair[1]).collect()
    }

    /// Runs the lines that the wrapper runs, then changes the variables as it
    /// does, and takes the changes back.
    #[cfg(unix)]
    #[test]
    fn the_wrapper_keeps_every_variable_that_it_changes() {
        let changed = changed_by_the_wrapper();
        for name in ["LD_LIBRARY_PATH", "FONTCONFIG_FILE", "XDG_DATA_DIRS"] {
            assert!(changed.contains(&name), "the flake is read: {changed:?}");
        }
        let sets: String = changed
            .iter()
            .map(|name| format!("export {name}=/nix/store/changed\n"))
            .collect();
        let odd = "a b\n$HOME 'x' \"y\" \\ =";
        for before in [None, Some(""), Some("/opt/one:/opt/two"), Some(odd)] {
            let mut shell = std::process::Command::new("/bin/sh");
            shell
                .arg("-c")
                .arg(format!("{WRAPPER}\n{sets}\nexec \"$0\" -0"))
                .arg(crate::find_program("env", std::env::var_os("PATH").as_deref()).expect("env"))
                .env_clear();
            for name in &changed {
                if let Some(before) = before {
                    shell.env(name, before);
                }
            }
            let output = shell.output().expect("run the wrapper's lines");
            assert!(output.status.success(), "{output:?}");
            let text = String::from_utf8(output.stdout).expect("text");
            let current = text.split_terminator('\0').map(|pair| {
                let (name, value) = pair.split_once('=').expect("a variable");
                (name.into(), value.into())
            });
            let restored = session_environment(current);
            for name in &changed {
                let value = restored.get(std::ffi::OsStr::new(name));
                assert_eq!(value.and_then(|value| value.to_str()), before, "{name}");
            }
            assert!(
                !restored
                    .keys()
                    .any(|name| name.to_string_lossy().starts_with(KEPT)),
                "{restored:?}"
            );
        }
    }
}
