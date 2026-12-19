use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::{Start, find_program};

/// An editor whose arguments are known from its documentation.
#[derive(Debug)]
pub struct Editor {
    pub id: &'static str,
    pub title: &'static str,
    /// In the order they are looked for.
    programs: &'static [&'static str],
    line: LineArgument,
}

#[derive(Clone, Copy, Debug)]
enum LineArgument {
    /// `--goto <file>:<line>`, in which only the colons count.
    Goto,
    /// `<file>:<line>`
    Suffix,
    /// `--line <line> <file>`
    Option,
}

pub static EDITORS: &[Editor] = &[
    Editor {
        id: "vscode",
        title: "Visual Studio Code",
        programs: &["code"],
        line: LineArgument::Goto,
    },
    Editor {
        id: "vscodium",
        title: "VSCodium",
        programs: &["codium"],
        line: LineArgument::Goto,
    },
    Editor {
        id: "zed",
        title: "Zed",
        // Some distributions call it `zeditor`, as ZFS has a `zed` of its own.
        programs: &["zeditor", "zed"],
        line: LineArgument::Suffix,
    },
    Editor {
        id: "idea",
        title: "IntelliJ IDEA",
        programs: &["idea", "idea.sh"],
        line: LineArgument::Option,
    },
];

pub fn editor(id: &str) -> Option<&'static Editor> {
    EDITORS.iter().find(|editor| editor.id == id)
}

impl Editor {
    /// Its program in the directories of `path`.
    pub fn find(&self, path: Option<&OsStr>) -> Option<PathBuf> {
        self.programs
            .iter()
            .filter_map(|name| find_program(name, path))
            .find(|program| !is_of_zfs(program))
    }

    pub fn start(&self, program: PathBuf, file: &Path, line: Option<usize>) -> Start {
        let bare = || vec![file.as_os_str().to_owned()];
        let with_line = |line: usize| {
            let mut argument = file.as_os_str().to_owned();
            argument.push(format!(":{line}"));
            argument
        };
        let arguments = match (self.line, line) {
            (_, None) => bare(),
            // A name that would be read as a place in another file goes
            // without its line.
            (LineArgument::Goto, Some(line)) if !has(file, |name| name.contains(':')) => {
                vec!["--goto".into(), with_line(line)]
            }
            (LineArgument::Suffix, Some(line)) if !has(file, reads_as_a_place) => {
                vec![with_line(line)]
            }
            (LineArgument::Goto | LineArgument::Suffix, Some(_)) => bare(),
            (LineArgument::Option, Some(line)) => vec![
                "--line".into(),
                OsString::from(line.to_string()),
                file.as_os_str().to_owned(),
            ],
        };
        Start { program, arguments }
    }
}

/// A path that is not text has it too: nobody knows how it would be read.
fn has(file: &Path, what: fn(&str) -> bool) -> bool {
    file.to_str().is_none_or(what)
}

/// `name:12`, `name(12)` and `name(12,3)` are places to Zed, which also trims
/// what stands around a name.
fn reads_as_a_place(name: &str) -> bool {
    let has_number = name
        .split('(')
        .skip(1)
        .any(|rest| rest.starts_with(|first: char| first.is_ascii_digit()));
    has_number || name.contains(':') || name.chars().any(char::is_control) || name.trim() != name
}

/// The ZFS event daemon is called `zed` as well.
fn is_of_zfs(program: &Path) -> bool {
    let Ok(program) = program.canonicalize() else {
        return false;
    };
    program.file_name().is_some_and(|name| name == "zed")
        && program
            .parent()
            .is_some_and(|beside| beside.join("zpool").exists() || beside.join("zfs").exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(id: &str, file: &str, line: Option<usize>) -> Vec<String> {
        let start =
            editor(id)
                .expect("a known editor")
                .start("/bin/it".into(), Path::new(file), line);
        let text = |argument: OsString| argument.into_string().expect("text");
        start.arguments.into_iter().map(text).collect()
    }

    #[test]
    fn each_editor_is_given_the_line_as_it_takes_it() {
        let file = "/work/app/(auth)/a b.rs";
        let line = Some(12);
        assert_eq!(
            arguments("vscode", file, line),
            ["--goto", "/work/app/(auth)/a b.rs:12"]
        );
        assert_eq!(
            arguments("vscodium", file, line),
            arguments("vscode", file, line)
        );
        assert_eq!(arguments("zed", file, line), ["/work/app/(auth)/a b.rs:12"]);
        assert_eq!(arguments("idea", file, line), ["--line", "12", file]);
        for editor in EDITORS {
            assert_eq!(arguments(editor.id, file, None), [file], "{}", editor.id);
        }
    }

    #[test]
    fn a_name_that_reads_as_a_place_is_given_alone() {
        for file in ["/w/a.rs:7", "/w/a:7:9", "/w/:"] {
            for id in ["vscode", "vscodium", "zed"] {
                assert_eq!(arguments(id, file, Some(3)), [file], "{id}");
            }
            assert_eq!(arguments("idea", file, Some(3)), ["--line", "3", file]);
        }
        for file in ["/w/a(7)", "/w/a.rs(7,2)", "/w/a\nb", "/w/a "] {
            assert_eq!(arguments("zed", file, Some(3)), [file], "{file:?}");
        }
    }

    #[test]
    fn a_hostile_name_is_part_of_one_argument() {
        for name in ["-rf", "--goto", "a\nb", "it's", "\"x\"", "{line}", "$(id)"] {
            let file = format!("/w/{name}");
            for editor in EDITORS {
                let given = arguments(editor.id, &file, Some(3));
                let holding: Vec<_> = given.iter().filter(|given| given.contains(name)).collect();
                // `--goto` is an option of its own as well.
                let file_arguments: Vec<_> = holding
                    .into_iter()
                    .filter(|given| given.starts_with(&file))
                    .collect();
                assert_eq!(file_arguments.len(), 1, "{} {name:?}", editor.id);
                assert!(
                    given
                        .iter()
                        .all(|given| given.starts_with(&file) || is_own(given)),
                    "{} {name:?}: {given:?}",
                    editor.id
                );
            }
        }
        fn is_own(argument: &str) -> bool {
            ["--goto", "--line", "3"].contains(&argument)
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_zed_of_zfs_is_not_the_editor() {
        use crate::lookup::tests::{Programs, path_of};
        let zfs = Programs::holding(&["zed", "zpool"]);
        let zed = editor("zed").expect("Zed");
        assert_eq!(zed.find(Some(&path_of(&[&zfs]))), None);
        let editors = Programs::holding(&["zeditor"]);
        assert_eq!(
            zed.find(Some(&path_of(&[&zfs, &editors]))),
            Some(editors.path("zeditor"))
        );
        let plain = Programs::holding(&["zed"]);
        assert_eq!(zed.find(Some(&path_of(&[&plain]))), Some(plain.path("zed")));
    }
}
