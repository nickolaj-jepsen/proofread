//! What another computer asks or answers is not taken at its word: it may have
//! been written by hand.

use std::path::Path;

use crate::answers::{MAX_DEFINITIONS, MAX_EXCERPT, MAX_LINE, MAX_USES};
use crate::{Answer, Ask, Definition, Failure, Found, Progress, Source};

const MAX_PATH: usize = 4096;
/// A sentence, or the last that a server said.
const MAX_SAID: usize = 64 * 1024;
const MAX_NOTES: usize = 100;
const MAX_FIRST: usize = 5000;

impl Ask {
    /// Whether it can be asked of, or by, another computer.
    pub fn check(&self) -> Result<(), String> {
        let id = &self.tree.id;
        if id.len() != 40 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("The revision has no full id.".to_owned());
        }
        if self.tree.repository.len() > MAX_PATH {
            return Err("The name of the repository is too long.".to_owned());
        }
        if !is_in_tree(&self.question.place().path) {
            return Err("The file is not in the revision.".to_owned());
        }
        if self.first.len() > MAX_FIRST || !self.first.iter().all(|path| is_in_tree(path)) {
            return Err("The files to look in first are not in the revision.".to_owned());
        }
        let folders = self.checkout.iter().chain(self.programs.values());
        for path in folders {
            if !is_full(path) {
                return Err(format!("{} can't be used there.", path.display()));
            }
        }
        Ok(())
    }
}

impl Progress {
    /// Whether it is one that [`Languages::ask`](crate::Languages::ask) could
    /// have given, so that what it names can be shown.
    pub fn is_sound(&self) -> bool {
        let is_short = |text: &String| text.len() <= MAX_SAID;
        match self {
            Self::Working(_) | Self::Failed(Failure::NoSandbox) => true,
            Self::Failed(Failure::NoServer { sought: said, .. } | Failure::Other(said)) => {
                is_short(said)
            }
            Self::Done { answer, notes } => {
                notes.len() <= MAX_NOTES
                    && notes.iter().all(is_short)
                    && match answer {
                        Answer::Definitions(definitions) => {
                            definitions.len() <= MAX_DEFINITIONS
                                && definitions.iter().all(is_definition)
                        }
                        Answer::Uses { uses, .. } => {
                            uses.len() <= MAX_USES && uses.iter().all(is_found)
                        }
                    }
            }
        }
    }
}

fn is_definition(definition: &Definition) -> bool {
    let line = definition.found.line.checked_sub(definition.first_line);
    is_found(&definition.found)
        && definition.first_line > 0
        && definition.excerpt.len() <= MAX_EXCERPT
        && definition.excerpt.iter().all(|line| is_line(line))
        && line.and_then(|line| definition.excerpt.get(line)) == Some(&definition.found.text)
}

fn is_found(found: &Found) -> bool {
    let is_source = match &found.source {
        Source::Tree(path) => is_in_tree(path),
        Source::Outside { label, path } => label.len() <= MAX_PATH && is_full(path),
    };
    is_source
        // No file has more, and what is added to it stays a number.
        && (1..=u32::MAX as usize).contains(&found.line)
        && is_line(&found.text)
        && found.text.get(found.name.clone()).is_some()
}

fn is_line(text: &str) -> bool {
    text.len() <= MAX_LINE && !text.contains('\n')
}

/// A path that is not text could not be sent. One of a Unix host is not a full
/// one to Windows.
fn is_full(path: &Path) -> bool {
    let is_absolute = |text: &str| text.starts_with('/') || path.is_absolute();
    path.to_str()
        .is_some_and(|text| is_absolute(text) && text.len() <= MAX_PATH)
}

fn is_in_tree(path: &str) -> bool {
    path.len() <= MAX_PATH
        && !path.contains('\0')
        && path.split('/').all(|name| !matches!(name, "" | "." | ".."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Isolation, Language, Place, Question, Stage, Tree};

    fn ask() -> Ask {
        Ask {
            tree: Tree {
                repository: "ssh://dev/srv/app/.git".to_owned(),
                id: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            },
            question: Question::Uses(Place {
                path: "src/a.rs".to_owned(),
                line: 1,
                column: 0,
            }),
            checkout: Some("/srv/app".into()),
            programs: [(Language::Go, "/opt/gopls".into())].into(),
            isolation: Isolation::Required,
            first: vec!["web/z.ts".to_owned()],
        }
    }

    #[test]
    fn an_ask_that_leads_out_of_the_revision_is_refused() {
        assert_eq!(ask().check(), Ok(()));
        let in_file = |path: &str| {
            let mut ask = ask();
            let (line, column) = (1, 0);
            ask.question = Question::Definition(Place {
                path: path.to_owned(),
                line,
                column,
            });
            ask
        };
        let hostile = ["", "/etc/passwd", "../a.rs", "a/../../b.rs", "./a", "a//b"];
        for path in hostile.into_iter().chain(["a\0b"]) {
            assert!(in_file(path).check().is_err(), "{path:?}");
            let mut first = ask();
            first.first.push(path.to_owned());
            assert!(first.check().is_err(), "{path:?}");
        }
        for id in ["", "main", "--upload-pack=x", &"g".repeat(40)] {
            let mut ask = ask();
            ask.tree.id = id.to_owned();
            assert!(ask.check().is_err(), "{id}");
        }
        let mut relative = ask();
        relative.checkout = Some("srv/app".into());
        assert!(relative.check().is_err());
        let mut relative = ask();
        relative.programs = [(Language::Go, "gopls".into())].into();
        assert!(relative.check().is_err());
        let mut many = ask();
        many.first = vec!["a.rs".to_owned(); MAX_FIRST + 1];
        assert!(many.check().is_err());
        let mut long = ask();
        long.tree.repository = "x".repeat(MAX_PATH + 1);
        assert!(long.check().is_err());
    }

    fn found() -> Found {
        Found {
            source: Source::Tree("src/a.rs".to_owned()),
            line: 3,
            name: 3..5,
            text: "fn \u{e9}() {}".to_owned(),
            is_test: false,
        }
    }

    fn defined(change: impl FnOnce(&mut Definition)) -> Progress {
        let mut definition = Definition {
            first_line: 2,
            excerpt: vec!["/// It is.".to_owned(), found().text],
            found: found(),
        };
        change(&mut definition);
        Progress::Done {
            answer: Answer::Definitions(vec![definition]),
            notes: Vec::new(),
        }
    }

    fn uses(uses: Vec<Found>) -> Progress {
        let left_out = usize::MAX;
        Progress::Done {
            answer: Answer::Uses { uses, left_out },
            notes: vec!["Some.".to_owned()],
        }
    }

    #[test]
    fn an_answer_that_could_not_be_shown_is_not_sound() {
        assert!(Progress::Working(Stage::Asking).is_sound());
        assert!(defined(|_| {}).is_sound());
        assert!(uses(vec![found(); MAX_USES]).is_sound());
        assert!(!uses(vec![found(); MAX_USES + 1]).is_sound());
        #[expect(clippy::reversed_empty_ranges, reason = "it is what a host may send")]
        for name in [3..4, 0..99, 5..3] {
            let mut found = found();
            found.name = name;
            assert!(!uses(vec![found]).is_sound());
        }
        for line in [0, usize::MAX] {
            let mut found = found();
            found.line = line;
            assert!(!uses(vec![found]).is_sound());
        }
        for source in [
            Source::Tree("../a.rs".to_owned()),
            Source::Outside {
                label: "a".to_owned(),
                path: "a.rs".into(),
            },
        ] {
            let mut found = found();
            found.source = source;
            assert!(!uses(vec![found]).is_sound());
        }
        assert!(!defined(|it| it.first_line = 4).is_sound());
        assert!(!defined(|it| it.first_line = 0).is_sound());
        assert!(!defined(|it| it.first_line = 1).is_sound());
        assert!(!defined(|it| it.excerpt.clear()).is_sound());
        assert!(!defined(|it| it.excerpt.extend(vec![String::new(); 20])).is_sound());
        let long = "x".repeat(MAX_SAID + 1);
        assert!(!Progress::Failed(Failure::Other(long)).is_sound());
    }
}
