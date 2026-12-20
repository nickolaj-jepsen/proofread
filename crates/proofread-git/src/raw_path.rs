use std::borrow::Cow;
use std::path::Path;

/// The path Git's bytes name. Unix takes them as they are. Windows names are
/// Unicode, so bytes that are not UTF-8 are replaced there.
#[cfg(unix)]
pub(crate) fn path_of(raw: &[u8]) -> Cow<'_, Path> {
    use std::os::unix::ffi::OsStrExt as _;
    Cow::Borrowed(Path::new(std::ffi::OsStr::from_bytes(raw)))
}

#[cfg(not(unix))]
pub(crate) fn path_of(raw: &[u8]) -> Cow<'_, Path> {
    match String::from_utf8_lossy(raw) {
        Cow::Borrowed(text) => Cow::Borrowed(Path::new(text)),
        Cow::Owned(text) => Cow::Owned(text.into()),
    }
}
