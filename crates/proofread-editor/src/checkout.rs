use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

/// Why a path of the review is no file to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotInCheckout {
    Missing,
    /// It is, or leads through a link to, something that is not the checkout's.
    Outside,
    NotAFile,
    Unreadable,
}

/// The file at `path` in the checkout, with every link followed, so what was
/// checked is what is opened.
pub fn file_in(checkout: &Path, path: &Path) -> Result<PathBuf, NotInCheckout> {
    if !is_inside(path) {
        return Err(NotInCheckout::Outside);
    }
    // Not as Windows itself answers: an editor is handed this path.
    let checkout = dunce::canonicalize(checkout).map_err(why)?;
    let file = dunce::canonicalize(checkout.join(path)).map_err(why)?;
    let inside = file
        .strip_prefix(&checkout)
        .map_err(|_| NotInCheckout::Outside)?;
    // A link can lead to Git's own files as well.
    if !is_inside(inside) || inside.components().any(|part| part.as_os_str() == ".git") {
        return Err(NotInCheckout::Outside);
    }
    let found = file.metadata().map_err(why)?;
    match found.is_file() {
        true => Ok(file),
        false => Err(NotInCheckout::NotAFile),
    }
}

fn is_inside(path: &Path) -> bool {
    let mut parts = path.components().peekable();
    parts.peek().is_some() && parts.all(|part| matches!(part, Component::Normal(_)))
}

fn why(error: std::io::Error) -> NotInCheckout {
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => NotInCheckout::Missing,
        _ => NotInCheckout::Unreadable,
    }
}

/// `None` for what is not text, cannot be read or is longer than `limit`.
pub fn read_text(file: &Path, limit: usize) -> Option<String> {
    let file = std::fs::File::open(file).ok()?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= limit).then(|| String::from_utf8(bytes).ok())?
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Checkout(tempfile::TempDir);

    impl Checkout {
        fn new() -> Self {
            let directory = tempfile::TempDir::new().expect("a temporary directory");
            std::fs::create_dir_all(directory.path().join("work/src")).expect("a checkout");
            std::fs::create_dir_all(directory.path().join("work/.git")).expect("its Git folder");
            std::fs::write(directory.path().join("secret"), "secret").expect("a file outside");
            std::fs::write(directory.path().join("work/.git/config"), "").expect("Git's file");
            Self(directory)
        }

        fn path(&self) -> PathBuf {
            let root = dunce::canonicalize(self.0.path()).expect("the directory");
            root.join("work")
        }

        fn holding(&self, name: &str) -> PathBuf {
            let file = self.path().join(name);
            std::fs::write(&file, "text").expect("a file");
            file
        }

        fn find(&self, path: &str) -> Result<PathBuf, NotInCheckout> {
            file_in(&self.path(), Path::new(path))
        }
    }

    #[test]
    fn an_ordinary_file_is_found_whatever_it_is_called() {
        let checkout = Checkout::new();
        for name in [
            "src/a.rs",
            "-rf",
            "a\nb",
            "it's \"x\"",
            "a:9",
            "{line}",
            ".gitignore",
        ] {
            let file = checkout.holding(name);
            assert_eq!(checkout.find(name), Ok(file), "{name:?}");
        }
    }

    #[test]
    fn a_link_is_followed_only_inside_the_checkout() {
        let checkout = Checkout::new();
        let file = checkout.holding("src/a.rs");
        let link = |to: &str, name: &str| symlink(to, checkout.path().join(name)).expect("a link");
        link("src/a.rs", "inside");
        link("../secret", "out");
        link("/etc/passwd", "absolute");
        link("..", "up");
        link(".git", "git");
        link(".git/config", "config");
        link("nothing", "dangling");
        link("around", "around");
        assert_eq!(checkout.find("inside"), Ok(file));
        for name in [
            "out",
            "absolute",
            "up/secret",
            "up/work/../secret",
            "git/config",
            "config",
        ] {
            assert_eq!(checkout.find(name), Err(NotInCheckout::Outside), "{name}");
        }
        assert_eq!(checkout.find("dangling"), Err(NotInCheckout::Missing));
        assert_eq!(checkout.find("around"), Err(NotInCheckout::Unreadable));
    }

    #[test]
    fn what_is_no_file_of_the_checkout_is_refused() {
        let checkout = Checkout::new();
        checkout.holding("a");
        for name in [
            "",
            "/etc/passwd",
            "../secret",
            "src/../../secret",
            "src/../a",
            ".git/config",
        ] {
            assert_eq!(checkout.find(name), Err(NotInCheckout::Outside), "{name}");
        }
        for name in ["gone", "src/gone", "a/below"] {
            assert_eq!(checkout.find(name), Err(NotInCheckout::Missing), "{name}");
        }
        assert_eq!(checkout.find("src"), Err(NotInCheckout::NotAFile));
        let socket = checkout.path().join("socket");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("a socket");
        assert_eq!(checkout.find("socket"), Err(NotInCheckout::NotAFile));
    }

    #[test]
    fn only_text_within_the_limit_is_read() {
        let checkout = Checkout::new();
        let file = checkout.holding("a");
        assert_eq!(read_text(&file, 4).as_deref(), Some("text"));
        assert_eq!(read_text(&file, 3), None);
        std::fs::write(&file, [0xff, 0xfe]).expect("no text");
        assert_eq!(read_text(&file, 4), None);
        assert_eq!(read_text(&checkout.path(), 4), None);
    }
}
