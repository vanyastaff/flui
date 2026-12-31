//! This crate's `clippy.toml` against the repository's. clippy reads the nearest one alone, so an entry
//! the root gains and this file lacks is a rule that does not hold here, and nothing else says so.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use toml::Value;

/// What this file says otherwise than the root, and why: the text path takes no FLUI lock
/// (ADR-0416 §3).
const DIFFERS: [&str; 4] = [
    "disallowed-types: flui_foundation::sync::CrossThreadMutex",
    "disallowed-types: std::sync::Condvar",
    "disallowed-types: std::sync::Mutex",
    "disallowed-types: std::sync::RwLock",
];

/// Each setting of the configuration at `path` in the crate by its name, and an entry of a list of paths by the list and its path.
fn settings(path: &str) -> BTreeMap<String, Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    let text = fs::read_to_string(&path).expect("the checkout has the configuration");
    let table = text.parse::<toml::Table>().expect("a clippy.toml is TOML");
    let mut settings = BTreeMap::new();
    for (name, value) in table {
        match value {
            Value::Array(entries) => {
                for entry in entries {
                    let path = entry
                        .get("path")
                        .unwrap_or(&entry)
                        .as_str()
                        .expect("an entry names a path");
                    let twice = settings.insert(format!("{name}: {path}"), entry.clone());
                    assert!(twice.is_none(), "`{name}` names {path} twice");
                }
            }
            value => {
                settings.insert(name, value);
            }
        }
    }
    settings
}

/// Fails on an entry of the root that is missing here, on one that says something else, and on one
/// that only this file has, unless [`DIFFERS`] names it.
///
/// Red-check: a ban of the root is not copied.
/// ```diff
/// clippy.toml
/// -    { path = "std::thread::sleep", reason = "ADR-0634: wait for the event, on a channel or a CrossThreadCondvar with a deadline; a test asks flui_foundation::testing::eventually, or moves a virtual clock" },
/// ```
#[test]
fn this_crates_configuration_is_the_roots_but_for_the_text_path() {
    let (root, own) = (settings("../../clippy.toml"), settings("clippy.toml"));
    let differs = root
        .keys()
        .chain(own.keys())
        .filter(|name| root.get(*name) != own.get(*name))
        .map(String::as_str)
        .collect::<BTreeSet<&str>>();
    assert_eq!(differs.into_iter().collect::<Vec<&str>>(), DIFFERS);
}
