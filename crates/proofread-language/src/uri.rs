use std::path::{Path, PathBuf};

/// `None` for a path no address can be made of.
pub(crate) fn of_path(path: &Path) -> Option<String> {
    let mut uri = "file://".to_owned();
    let bytes = bytes_of(path)?;
    if !bytes.starts_with(b"/") {
        uri.push('/');
    }
    for byte in bytes {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                uri.push(char::from(byte));
            }
            b':' if cfg!(windows) => uri.push(':'),
            _ => {
                use std::fmt::Write;
                write!(uri, "%{byte:02X}").ok()?;
            }
        }
    }
    Some(uri)
}

/// The file it is the address of, when it is one of a file on this computer and
/// has no `..` in it.
pub(crate) fn to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(rest.len());
    let mut rest = rest.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(if byte == b'%' {
            hex(rest.next()?)? * 16 + hex(rest.next()?)?
        } else {
            byte
        });
    }
    if bytes.contains(&0) {
        return None;
    }
    let path = path_of(bytes)?;
    let is_plain = path
        .components()
        .all(|part| part != std::path::Component::ParentDir);
    (is_plain && path.is_absolute()).then_some(path)
}

fn hex(digit: u8) -> Option<u8> {
    u8::try_from(char::from(digit).to_digit(16)?).ok()
}

#[cfg(unix)]
fn bytes_of(path: &Path) -> Option<Vec<u8>> {
    Some(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec())
}

#[cfg(unix)]
#[allow(clippy::unnecessary_wraps, reason = "elsewhere there may be none")]
fn path_of(bytes: Vec<u8>) -> Option<PathBuf> {
    let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(bytes);
    Some(name.into())
}

#[cfg(not(unix))]
fn bytes_of(path: &Path) -> Option<Vec<u8>> {
    Some(path.to_str()?.replace('\\', "/").into_bytes())
}

/// `/c:/folder`, with the letter as the system writes it.
#[cfg(not(unix))]
fn path_of(bytes: Vec<u8>) -> Option<PathBuf> {
    let text = String::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('/')?;
    let (drive, rest) = text.split_at_checked(1)?;
    Some(PathBuf::from(
        format!("{}{rest}", drive.to_ascii_uppercase()).replace('/', "\\"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_path_comes_back_from_its_address() {
        for path in ["/a/b.rs", "/a b/ø[id]/%41#?.ts", "/node_modules/@types/x:y"] {
            let uri = of_path(Path::new(path)).unwrap();
            assert!(uri.is_ascii());
            assert_eq!(to_path(&uri).unwrap(), Path::new(path));
        }
        assert_eq!(to_path("file:///a/%C3%B8").unwrap(), Path::new("/a/ø"));
    }

    #[cfg(windows)]
    #[test]
    fn a_path_comes_back_from_its_address() {
        let uri = of_path(Path::new("C:\\a b\\c.rs")).unwrap();
        assert_eq!(uri, "file:///C:/a%20b/c.rs");
        assert_eq!(
            to_path("file:///c%3A/a%20b/c.rs").unwrap(),
            Path::new("C:\\a b\\c.rs")
        );
    }

    #[test]
    fn an_address_that_is_no_plain_file_is_refused() {
        for uri in [
            "bundled:///libs/lib.dom.d.ts",
            "file://server/share",
            "file:///a/../b",
            "file:///a/%2E%2e/b",
            "file:///a%00b",
            "file:///a%4",
            "",
        ] {
            assert_eq!(to_path(uri), None, "{uri}");
        }
    }
}
