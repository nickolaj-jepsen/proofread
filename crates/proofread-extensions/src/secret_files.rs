//! Secrets that another tool decrypts to a file, and `managed.json` gives the
//! path of. Nothing here writes, copies or deletes such a file.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use proofread_atomic_file::read_text;

use crate::secrets::{MAX_SECRET, Secret};

const NIX_STORE: &str = "/nix/store";

const RUNTIME_DIR: &str = "XDG_RUNTIME_DIR";

/// The folders a path can start from, and the store nothing secret is in.
#[derive(Clone)]
pub(crate) struct Places {
    runtime_dir: Option<PathBuf>,
    home: Option<PathBuf>,
    store: PathBuf,
}

impl Places {
    pub(crate) fn from_environment() -> Self {
        Self::with(&|name| std::env::var_os(name))
    }

    fn with(lookup: &dyn Fn(&str) -> Option<OsString>) -> Self {
        let folder = |name| {
            lookup(name)
                .map(PathBuf::from)
                .filter(|folder| folder.is_absolute())
        };
        Self {
            runtime_dir: folder(RUNTIME_DIR),
            home: folder("HOME").or_else(|| folder("USERPROFILE").filter(|_| cfg!(windows))),
            store: NIX_STORE.into(),
        }
    }

    /// Reads one for the background: the file can be on a disk that is slow to
    /// answer. An error says why in a sentence, and nothing of what is in it.
    pub(crate) fn read(&self, written: &str) -> Result<Secret, String> {
        let path = self.full(written)?;
        let in_store = || {
            "It is in the Nix store, which every user of this computer can read, so it is not used."
                .to_owned()
        };
        if plain(&path).starts_with(&self.store) {
            return Err(in_store());
        }
        let unreadable = |error: std::io::Error| match error.kind() {
            ErrorKind::NotFound => "There is no such file.".to_owned(),
            ErrorKind::PermissionDenied => "You may not read it.".to_owned(),
            ErrorKind::FileTooLarge => format!(
                "It is larger than {} KB, the most that is read.",
                MAX_SECRET / 1024
            ),
            // The error would name what is in it.
            ErrorKind::InvalidData => "It is not text.".to_owned(),
            _ => format!("It cannot be read: {error}."),
        };
        let path = path.canonicalize().map_err(unreadable)?;
        if path.starts_with(&self.store) {
            return Err(in_store());
        }
        // Anything else can keep a reader waiting for ever.
        if !path.metadata().map_err(unreadable)?.is_file() {
            return Err("It is not a file.".to_owned());
        }
        let text = read_text(&path, MAX_SECRET)
            .map_err(unreadable)?
            .ok_or_else(|| unreadable(ErrorKind::NotFound.into()))?;
        Secret::entered(&text).map_err(|_| "It is empty.".to_owned())
    }

    /// The beginnings that agenix and sops-nix leave for whoever reads the
    /// path. Nothing else in one stands for anything.
    fn full(&self, written: &str) -> Result<PathBuf, String> {
        let Some((start, rest)) = start_of(written) else {
            return Err("managed.json does not give its full path.".to_owned());
        };
        let (folder, name) = match start {
            Start::Root => return Ok(written.into()),
            Start::RuntimeDir => (&self.runtime_dir, RUNTIME_DIR),
            Start::Home => (&self.home, "HOME"),
        };
        folder
            .as_ref()
            .map(|folder| folder.join(rest))
            .ok_or_else(|| format!("{name} is not set, so it is not known where that is."))
    }
}

enum Start {
    Root,
    RuntimeDir,
    Home,
}

fn start_of(written: &str) -> Option<(Start, &str)> {
    let after = |start: &str| written.strip_prefix(start);
    if let Some(rest) = after("${XDG_RUNTIME_DIR}/").or_else(|| after("%r/")) {
        return Some((Start::RuntimeDir, rest.trim_start_matches('/')));
    }
    if let Some(rest) = after("~/") {
        return Some((Start::Home, rest.trim_start_matches('/')));
    }
    Path::new(written)
        .is_absolute()
        .then_some((Start::Root, written))
}

/// What can be shown of the path. Anything else in its place can be the secret
/// itself, put there by mistake.
pub(crate) fn shown(written: &str) -> Option<&str> {
    let is_path = start_of(written).is_some() && !written.chars().any(char::is_control);
    is_path.then_some(written)
}

/// Without the steps back that could hide where it is.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            part => plain.push(part),
        }
    }
    plain
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    const KEY: &str = "made-up key";

    struct Home(tempfile::TempDir);

    impl Home {
        fn new() -> Self {
            let home = Self(tempfile::TempDir::new().expect("a directory"));
            for folder in ["run/agenix", "home", "store"] {
                fs::create_dir_all(home.path(folder)).expect("a folder");
            }
            home
        }

        fn path(&self, name: &str) -> PathBuf {
            let root = self.0.path().canonicalize().expect("the directory");
            root.join(name)
        }

        fn write(&self, name: &str, text: impl AsRef<[u8]>) -> String {
            fs::write(self.path(name), text).expect("a file");
            self.path(name).display().to_string()
        }

        fn places(&self) -> Places {
            Places {
                runtime_dir: Some(self.path("run")),
                home: Some(self.path("home")),
                store: self.path("store"),
            }
        }

        fn refused(&self, written: &str) -> String {
            match self.places().read(written) {
                Ok(_) => panic!("{written} was read"),
                Err(why) => why,
            }
        }
    }

    #[test]
    fn the_paths_agenix_and_sops_nix_give_are_followed() {
        let home = Home::new();
        home.write("run/agenix/key", format!("{KEY}\n"));
        home.write("home/key", format!("\n {KEY} "));
        let full = home.path("run/agenix/key").display().to_string();
        for written in [
            "${XDG_RUNTIME_DIR}/agenix/key",
            "%r/agenix/key",
            "~/key",
            full.as_str(),
        ] {
            let secret = home.places().read(written);
            assert_eq!(secret.as_ref().map(Secret::text), Ok(KEY), "{written}");
            assert_eq!(shown(written), Some(written));
        }
    }

    #[test]
    fn nothing_else_in_a_path_stands_for_anything() {
        let home = Home::new();
        home.write("home/key", KEY);
        for written in [
            "",
            "key",
            "./key",
            "~",
            "~root/key",
            "$HOME/key",
            "${HOME}/key",
            "$XDG_RUNTIME_DIR/key",
            "$(echo /tmp)/key",
            "`echo /tmp`/key",
            "%h/key",
            "%rkey",
        ] {
            assert_eq!(
                home.refused(written),
                "managed.json does not give its full path.",
                "{written}"
            );
            assert_eq!(shown(written), None, "{written}");
        }
        for name in ["${HOME}", "%r", "~", "$(id)"] {
            fs::create_dir(home.path(name)).expect("a folder with that name");
            let written = home.write(&format!("{name}/key"), KEY);
            assert!(home.places().read(&written).is_ok(), "{written} as it is");
        }
        assert_eq!(shown("/a\nb"), None);
    }

    #[test]
    fn without_the_folder_it_starts_from_it_leads_nowhere() {
        let places = Places::with(&|name| (name == "HOME").then(|| "relative".into()));
        for (written, name) in [
            ("%r/key", "XDG_RUNTIME_DIR"),
            ("${XDG_RUNTIME_DIR}/key", "XDG_RUNTIME_DIR"),
            ("~/key", "HOME"),
        ] {
            let why = places.read(written).err().expect("it is refused");
            assert!(why.starts_with(&format!("{name} is not set")), "{why}");
        }
    }

    #[test]
    fn what_is_in_the_nix_store_is_refused_however_it_is_reached() {
        let home = Home::new();
        let inside = home.write("store/key", KEY);
        symlink(&inside, home.path("home/link")).expect("a link");
        symlink(home.path("store"), home.path("home/all")).expect("a link");
        let around = home.path("home/../store/key").display().to_string();
        let gone = home.path("store/gone").display().to_string();
        for written in [&inside, "~/link", "~/all/key", &around, &gone] {
            let why = home.refused(written);
            assert!(
                why.starts_with("It is in the Nix store"),
                "{written}: {why}"
            );
        }

        // Home Manager links a home folder's files through the store.
        home.write("run/agenix/key", KEY);
        symlink(home.path("run/agenix/key"), home.path("store/out")).expect("a link");
        symlink(home.path("store/out"), home.path("home/out")).expect("a link");
        assert!(home.places().read("~/out").is_ok());
        assert_eq!(
            Places::with(&|_| None).read("/nix/store/gone").err(),
            Some(
                "It is in the Nix store, which every user of this computer can read, so it is \
                 not used."
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_file_that_cannot_be_used_says_why_and_not_what_is_in_it() {
        let home = Home::new();
        let most = "a".repeat(MAX_SECRET);
        home.write("home/empty", "\n");
        home.write("home/bytes", [b'k', 0xff]);
        home.write("home/long", format!("{most}a"));
        let closed = home.write("home/closed", KEY);
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).expect("close it");
        symlink("nowhere", home.path("home/dangling")).expect("a link");
        for (written, why) in [
            ("~/gone", "There is no such file."),
            ("~/dangling", "There is no such file."),
            ("~/empty", "It is empty."),
            ("~/bytes", "It is not text."),
            ("~/long", "It is larger than 64 KB, the most that is read."),
            ("~/closed", "You may not read it."),
            ("~/", "It is not a file."),
            ("/dev/null", "It is not a file."),
        ] {
            assert_eq!(home.refused(written), why, "{written}");
        }
        let mode = fs::metadata(&closed).expect("it").permissions().mode();
        assert_eq!(mode & 0o777, 0, "its permissions are left alone");
        home.write("home/most", most);
        assert!(home.places().read("~/most").is_ok());
    }
}
