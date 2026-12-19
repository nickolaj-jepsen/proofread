use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::programs::{is_workspace, opens_workspaces};
use crate::{Start, find_program};

const FILE: &str = "{file}";
const LINE: &str = "{line}";

/// A command that somebody wrote for an editor of their own. It is split into
/// words once, before anything is filled in: blanks separate words, and what
/// stands between two `'` or two `"` is taken as it is. Nothing else means
/// anything: no backslash, variable, `~` or `;`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    program: String,
    arguments: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandError {
    Empty,
    OpenQuote,
    NoFile,
    ProgramIsFilledIn,
    ProgramIsRelative,
    FileInText,
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "It names no program.",
            Self::OpenQuote => "A quote in it is not closed.",
            Self::NoFile => "It needs {file}, where the file's path goes.",
            Self::ProgramIsFilledIn => "It must begin with the program, not with {file} or {line}.",
            Self::ProgramIsRelative => "Its program must be a name on your PATH or a full path.",
            Self::FileInText => "{file} must not stand inside a longer text in quotes.",
        })
    }
}

impl Command {
    pub fn parse(text: &str) -> Result<Self, CommandError> {
        let mut words = split(text)?.into_iter();
        let program = words.next().filter(|program| !program.is_empty());
        let program = program.ok_or(CommandError::Empty)?;
        let arguments: Vec<String> = words.collect();
        if program.contains(FILE) || program.contains(LINE) {
            return Err(CommandError::ProgramIsFilledIn);
        }
        if program.contains('/') && !Path::new(&program).is_absolute() || program.starts_with('~') {
            return Err(CommandError::ProgramIsRelative);
        }
        let mut with_file = arguments
            .iter()
            .filter(|word| word.contains(FILE))
            .peekable();
        if with_file.peek().is_none() {
            return Err(CommandError::NoFile);
        }
        // Such a text is for a program that reads it as a command again, and
        // that would run what a file is called.
        if with_file.any(|word| word.contains(char::is_whitespace)) {
            return Err(CommandError::FileInText);
        }
        Ok(Self { program, arguments })
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn find(&self, path: Option<&OsStr>) -> Option<PathBuf> {
        find_program(&self.program, path)
    }

    /// Whether its program would not show this file, but do what it says.
    pub fn obeys(&self, file: &Path) -> bool {
        opens_workspaces(&self.program) && is_workspace(file)
    }

    /// Without a line it is the first.
    pub fn start(&self, program: PathBuf, file: &Path, line: Option<usize>) -> Start {
        let line = line.unwrap_or(1).to_string();
        let arguments = self.arguments.iter().map(|word| fill(word, file, &line));
        Start {
            program,
            arguments: arguments.collect(),
        }
    }
}

fn split(text: &str) -> Result<Vec<String>, CommandError> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut letters = text.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '\'' | '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match letters.next() {
                        None => return Err(CommandError::OpenQuote),
                        Some(inside) if inside == letter => break,
                        Some(inside) => word.push(inside),
                    }
                }
            }
            blank if blank.is_whitespace() => words.extend(word.take()),
            other => word.get_or_insert_default().push(other),
        }
    }
    words.extend(word);
    Ok(words)
}

/// From left to right once, so nothing in the file's path is filled in.
fn fill(word: &str, file: &Path, line: &str) -> OsString {
    let mut filled = OsString::new();
    let mut rest = word;
    loop {
        let next = [(FILE, file.as_os_str()), (LINE, OsStr::new(line))]
            .into_iter()
            .filter_map(|(name, value)| Some((rest.find(name)?, name, value)))
            .min_by_key(|(at, ..)| *at);
        let Some((at, name, value)) = next else {
            filled.push(rest);
            return filled;
        };
        filled.push(&rest[..at]);
        filled.push(value);
        rest = &rest[at + name.len()..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(command: &str, file: &str, line: Option<usize>) -> Vec<String> {
        let command = Command::parse(command).expect("a usable command");
        let start = command.start("/bin/it".into(), Path::new(file), line);
        let text = |argument: OsString| argument.into_string().expect("text");
        start.arguments.into_iter().map(text).collect()
    }

    #[test]
    fn blanks_separate_words_and_quotes_hold_them_together() {
        let words = |text| split(text).expect("closed quotes");
        assert_eq!(words("  a\tb  c "), ["a", "b", "c"]);
        assert_eq!(
            words(r#"'/opt/my ed' "x 'y'" z"#),
            ["/opt/my ed", "x 'y'", "z"]
        );
        assert_eq!(words(r#"a"b c"'d "e' '' "#), [r#"ab cd "e"#, ""]);
        assert_eq!(words(r"a\ b $HOME ~ ;"), [r"a\", "b", "$HOME", "~", ";"]);
        assert_eq!(words(""), [""; 0]);
        for open in ["'a", "a \"b", "'a\""] {
            assert_eq!(split(open), Err(CommandError::OpenQuote), "{open}");
        }
    }

    #[test]
    fn what_is_no_usable_command_is_refused() {
        use CommandError::*;
        for (text, why) in [
            ("", Empty),
            ("   ", Empty),
            ("'' {file}", Empty),
            ("edit", NoFile),
            ("edit {line} {File}", NoFile),
            ("edit '{file}", OpenQuote),
            ("{file}", ProgramIsFilledIn),
            ("/bin/{line} {file}", ProgramIsFilledIn),
            ("./edit {file}", ProgramIsRelative),
            ("bin/edit {file}", ProgramIsRelative),
            ("~/bin/edit {file}", ProgramIsRelative),
            ("sh -c 'vim {file}'", FileInText),
            ("sh -c \"vim '{file}'\" {file}", FileInText),
        ] {
            assert_eq!(Command::parse(text), Err(why), "{text}");
        }
    }

    #[test]
    fn the_file_and_the_line_are_filled_in_wherever_they_stand() {
        assert_eq!(
            filled("ed -e vi +{line} {file}", "/w/a b", Some(7)),
            ["-e", "vi", "+7", "/w/a b"]
        );
        assert_eq!(
            filled("ed --at={file}:{line}:1 {file}", "/w/a", Some(7)),
            ["--at=/w/a:7:1", "/w/a"]
        );
        assert_eq!(filled("ed {file}:{line}", "/w/a", None), ["/w/a:1"]);
    }

    #[test]
    fn nothing_in_a_name_is_split_or_filled_in_again() {
        for name in [
            "-rf", "a b", "a\nb", "it's", "\"x\"", "{line}", "{file}", "$(id)", "`id`", ";id",
            "a:9",
        ] {
            let file = format!("/w/{name}");
            assert_eq!(
                filled("ed +{line} {file}", &file, Some(3)),
                ["+3".to_owned(), file]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_text_stays_what_it_is() {
        use std::os::unix::ffi::OsStrExt as _;
        let file = Path::new(OsStr::from_bytes(b"/w/\xff{line}"));
        let start = Command::parse("ed {file}")
            .expect("a usable command")
            .start("/bin/it".into(), file, None);
        assert_eq!(start.arguments, [file.as_os_str()]);
    }
}
