//! What `crates/flui-native/platform-parity.toml` says of the system services, for the tests.

use std::collections::BTreeMap;

/// The row of each capability, by the capability's name.
const ROWS: [(&str, &str); 16] = [
    ("launcher", "open-a-url"),
    ("file-dialog", "open-save-and-folder-dialogs"),
    ("message-box", "message-box"),
    ("share", "share"),
    ("autostart", "launch-at-login"),
    ("global-shortcuts", "global-shortcuts"),
    ("taskbar", "taskbar-and-dock-progress-badge"),
    ("user-dirs", "user-folders"),
    ("quick-actions", "dock-menu-jump-list-recent-documents"),
    ("os", "os-information"),
    (
        "grants",
        "sandbox-aware-file-and-resource-access-the-layer-never-hands-an-app-a-path-it-cannot-use",
    ),
    ("secrets", "secure-storage"),
    ("notifications", "local-notifications"),
    ("status-icon", "tray-and-status-icon"),
    ("spelling", "spell-check"),
    ("system-sounds", "system-sounds-alert-beep"),
];

/// What a row says of one system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// `yes` or `partial`.
    There,
    /// `missing`: FLUI has no path to it.
    Missing,
    /// `na`: the system has no such concept.
    NoSuchThing,
}

/// The marks of the document, by row and column.
pub(crate) struct Marks(BTreeMap<String, toml::Table>);

impl Marks {
    /// Reads the document.
    pub(crate) fn read() -> Self {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../flui-native/platform-parity.toml"
        );
        let source = std::fs::read_to_string(path).expect("the parity source is in the workspace");
        let document: toml::Table = source.parse().expect("the parity source is TOML");
        let tables = |of: &toml::Value, key: &str| -> Vec<toml::Value> {
            let under = of.get(key).and_then(toml::Value::as_array);
            under.cloned().unwrap_or_default()
        };
        let mut rows = BTreeMap::new();
        for group in tables(&document.into(), "group") {
            for section in tables(&group, "section") {
                for row in tables(&section, "row") {
                    let id = row["id"].as_str().expect("a row has an id");
                    let status = row["status"].as_table().expect("a row has a status");
                    rows.insert(id.to_owned(), status.clone());
                }
            }
        }
        Self(rows)
    }

    /// What the row of the capability `name` says of `column`.
    pub(crate) fn of(&self, name: &str, column: &str) -> Mark {
        let row = ROWS.iter().find(|(capability, _)| *capability == name);
        let (_, row) = row.unwrap_or_else(|| panic!("no parity row is named for `{name}`"));
        match self.0[*row][column].as_str() {
            Some("yes" | "partial") => Mark::There,
            Some("missing") => Mark::Missing,
            Some("na") => Mark::NoSuchThing,
            other => panic!("`{row}` on `{column}` is {other:?}"),
        }
    }
}
