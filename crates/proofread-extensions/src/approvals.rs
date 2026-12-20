use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proofread_atomic_file::{DOCUMENT_MAX_BYTES, read_text, replace_privately};
use serde_json::{Map, Value, json};

use crate::authority::Request;

const FILE: &str = "plugin-approvals.json";
const VERSION: u64 = 1;

/// That a person lets a plugin run on this computer: the one with this id, in
/// this folder, whatever its version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Approval {
    pub(crate) path: PathBuf,
    pub(crate) version: String,
    pub(crate) requests: BTreeSet<Request>,
}

impl Approval {
    fn read(value: &Value) -> Option<Self> {
        let text = |name: &str| value.get(name)?.as_str().map(str::to_owned);
        let path = PathBuf::from(text("path")?);
        let requests = value.get("requests")?.as_array()?;
        Some(Self {
            path: path.is_absolute().then_some(path)?,
            version: text("version")?,
            requests: requests
                .iter()
                .map(|request| request.as_str().map(Request::new))
                .collect::<Option<_>>()?,
        })
    }

    fn write_into(&self, entry: &mut Map<String, Value>) -> Result<(), String> {
        let path = self.path.to_str().ok_or("its path is not text")?;
        let requests: Vec<&str> = self.requests.iter().map(Request::as_str).collect();
        entry.insert("path".to_owned(), json!(path));
        entry.insert("version".to_owned(), json!(self.version));
        entry.insert("requests".to_owned(), json!(requests));
        Ok(())
    }
}

/// `None` is an entry that cannot be read, or in a change one that is taken
/// back. Neither approves anything.
pub(crate) type Approvals = BTreeMap<String, Option<Approval>>;

#[derive(Clone, Debug)]
pub(crate) struct ApprovalsFile(PathBuf);

impl ApprovalsFile {
    pub(crate) fn in_data_home(data_home: &Path) -> Self {
        Self(data_home.join(FILE))
    }

    /// Nothing is approved by a file that cannot be read, nor by an entry that
    /// cannot.
    pub(crate) fn read(&self) -> Result<Approvals, String> {
        Ok(known(&self.document()?))
    }

    /// Returns what the file then approves. Read again first: another window
    /// may have saved since.
    pub(crate) fn save(&self, changes: &Approvals) -> Result<Approvals, String> {
        let before = self.document()?;
        let mut after = before.clone();
        after.insert("version".to_owned(), VERSION.into());
        let plugins = after
            .entry("plugins")
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(plugins) = plugins.as_object_mut() else {
            return Err(format!("{FILE} cannot be read"));
        };
        for (id, approval) in changes {
            match approval {
                Some(approval) => {
                    let entry = plugins.entry(id.clone()).or_insert(Value::Null);
                    if !entry.is_object() {
                        *entry = Value::Object(Map::new());
                    }
                    if let Some(entry) = entry.as_object_mut() {
                        approval
                            .write_into(entry)
                            .map_err(|why| format!("{FILE} could not be saved: {why}"))?;
                    }
                }
                None => {
                    plugins.remove(id);
                }
            }
        }
        let nothing_to_take_back = before.is_empty() && plugins.is_empty();
        if after != before && !nothing_to_take_back {
            serde_json::to_string_pretty(&after)
                .map_err(std::io::Error::other)
                .and_then(|text| replace_privately(&self.0, format!("{text}\n").as_bytes()))
                .map_err(|error| format!("{FILE} could not be saved: {error}"))?;
        }
        Ok(known(&after))
    }

    fn document(&self) -> Result<Map<String, Value>, String> {
        let text = match read_text(&self.0, DOCUMENT_MAX_BYTES) {
            Ok(Some(text)) => text,
            Ok(None) => return Ok(Map::new()),
            Err(error) => return Err(format!("{FILE} cannot be read: {error}")),
        };
        let document = match serde_json::from_str(&text) {
            Ok(Value::Object(document)) => document,
            Ok(_) => return Err(format!("{FILE} is not a JSON object")),
            Err(error) => return Err(format!("{FILE} is not valid JSON: {error}")),
        };
        if document.get("plugins").is_some_and(|it| !it.is_object()) {
            return Err(format!("{FILE} has something else in place of its plugins"));
        }
        match document.get("version").and_then(Value::as_u64) {
            Some(VERSION) => Ok(document),
            _ => Err(format!(
                "{FILE} is not of version {VERSION}, the one this build reads"
            )),
        }
    }
}

fn known(document: &Map<String, Value>) -> Approvals {
    document
        .get("plugins")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(id, entry)| (id.clone(), Approval::read(entry)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn approval(path: &str, requests: &[&str]) -> Approval {
        Approval {
            path: path.into(),
            version: "0.1.0".to_owned(),
            requests: requests.iter().copied().map(Request::new).collect(),
        }
    }

    fn change(id: &str, approval: Option<Approval>) -> Approvals {
        Approvals::from([(id.to_owned(), approval)])
    }

    fn file(place: &TempDir) -> ApprovalsFile {
        ApprovalsFile::in_data_home(place.path())
    }

    #[cfg(unix)]
    #[test]
    fn an_approval_is_read_back_as_it_was_given_and_taken_back() {
        let place = TempDir::new().expect("a temporary directory");
        assert_eq!(file(&place).read(), Ok(Approvals::new()));
        let one = approval("/plugins/one", &["network: a", "storage"]);
        let saved = file(&place).save(&change("one", Some(one.clone())));
        let only_one = Ok(change("one", Some(one)));
        assert_eq!(saved, only_one);
        assert_eq!(file(&place).read(), only_one);
        assert_eq!(
            file(&place).save(&change("one", None)),
            Ok(Approvals::new())
        );
        assert_eq!(file(&place).read(), Ok(Approvals::new()));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_current_user_may_read_the_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let place = TempDir::new().expect("a temporary directory");
        file(&place)
            .save(&change("one", Some(approval("/one", &[]))))
            .expect("saved");
        let found = std::fs::metadata(place.path().join(FILE)).expect("the file");
        assert_eq!(found.permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn what_another_window_saved_and_what_is_not_known_stay() {
        let place = TempDir::new().expect("a temporary directory");
        let path = place.path().join(FILE);
        let theirs = json!({
            "version": 1,
            "later": true,
            "plugins": {
                "one": {"path": "/one", "version": "1.0.0", "requests": [], "note": "theirs"},
                "bad": {"path": "relative", "version": "1.0.0", "requests": []},
                "worse": 3,
            }
        });
        std::fs::write(&path, theirs.to_string()).expect("written");
        let read = file(&place).read().expect("read");
        assert!(read["one"].is_some());
        assert_eq!((&read["bad"], &read["worse"]), (&None, &None));
        file(&place)
            .save(&change("two", Some(approval("/two", &[]))))
            .expect("saved");
        file(&place)
            .save(&change("one", Some(approval("/one", &["storage"]))))
            .expect("saved");
        let text = std::fs::read_to_string(&path).expect("the file");
        let now: Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(now["later"], json!(true));
        assert_eq!(now["plugins"]["one"]["note"], json!("theirs"));
        assert_eq!(now["plugins"]["one"]["requests"], json!(["storage"]));
        assert_eq!(now["plugins"]["bad"], theirs["plugins"]["bad"]);
        assert_eq!(now["plugins"]["two"]["path"], json!("/two"));
    }

    #[test]
    fn a_file_that_cannot_be_read_approves_nothing_and_is_never_overwritten() {
        let place = TempDir::new().expect("a temporary directory");
        let path = place.path().join(FILE);
        for text in [
            "{",
            "[]",
            r#"{"plugins": {}}"#,
            r#"{"version": 2, "plugins": {}}"#,
            r#"{"version": 1, "plugins": 3}"#,
        ] {
            std::fs::write(&path, text).expect("written");
            assert!(file(&place).read().is_err(), "{text}");
            let saved = file(&place).save(&change("one", Some(approval("/one", &[]))));
            assert!(saved.is_err_and(|why| why.contains(FILE)), "{text}");
            assert_eq!(std::fs::read_to_string(&path).expect("the file"), text);
        }
    }

    #[test]
    fn taking_back_what_was_never_given_makes_no_file() {
        let place = TempDir::new().expect("a temporary directory");
        file(&place)
            .save(&change("one", None))
            .expect("nothing to do");
        assert!(!place.path().join(FILE).exists());
    }
}
