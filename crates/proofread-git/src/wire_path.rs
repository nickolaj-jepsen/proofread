use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

// A Unix path is bytes and need not be UTF-8, while serde's own form for a
// path refuses one that is not. Windows cannot name such a path: one that
// arrives there from a Unix host is read with its odd bytes replaced.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Form<'a> {
    Text(std::borrow::Cow<'a, str>),
    Bytes(Vec<u8>),
}

impl<'a> Form<'a> {
    fn of(path: &'a Path) -> Self {
        match path.to_str() {
            Some(text) => Self::Text(text.into()),
            None => Self::Bytes(path.as_os_str().as_encoded_bytes().to_vec()),
        }
    }

    fn into_path(self) -> PathBuf {
        match self {
            Self::Text(text) => PathBuf::from(text.into_owned()),
            Self::Bytes(bytes) => crate::raw_path::path_of(&bytes).into_owned(),
        }
    }
}

pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    Form::of(path).serialize(serializer)
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
    Form::deserialize(deserializer).map(Form::into_path)
}

pub mod optional {
    use super::*;

    pub fn serialize<S: Serializer>(
        path: &Option<PathBuf>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        path.as_deref().map(Form::of).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<PathBuf>, D::Error> {
        Option::<Form>::deserialize(deserializer).map(|form| form.map(Form::into_path))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt as _;

    use super::*;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Holder {
        #[serde(with = "super")]
        path: PathBuf,
    }

    #[test]
    fn a_path_that_is_not_utf8_survives_the_trip() {
        let path = PathBuf::from(OsString::from_vec(b"/repo/\xff\xfe".to_vec()));
        let json = serde_json::to_string(&Holder { path: path.clone() }).expect("write");
        let read: Holder = serde_json::from_str(&json).expect("read");
        assert_eq!(read.path, path);
        let text: Holder = serde_json::from_str(r#"{"path":"/srv/repo"}"#).expect("read text");
        assert_eq!(text.path, Path::new("/srv/repo"));
    }
}
