//! The theme of an Android application as the resource its manifest names: the
//! system's light one, and its dark one while the device is in dark mode.
//!
//! The system draws with it what FLUI does not: the window before the first
//! frame, and the dialogs it builds for the application. The framework names no
//! theme without an action bar that follows the device, so the package carries
//! a style of its own, which `values-night` answers for dark mode.

use std::path::{Path, PathBuf};

use crate::build::android_resources;
use crate::build::error::BuildResult;

/// The value of the manifest's `android:theme`.
pub(crate) const REFERENCE: &str = "@style/FluiTheme";

/// Each resource directory and the system theme its style stands for.
const THEMES: [(&str, &str); 2] = [
    (
        "values",
        "@android:style/Theme.DeviceDefault.Light.NoActionBar",
    ),
    (
        "values-night",
        "@android:style/Theme.DeviceDefault.NoActionBar",
    ),
];

/// Write the theme into the project at `project`, where an application's own
/// resources stand; the paths of its files.
///
/// # Errors
///
/// [`BuildError::InvalidConfig`] when a file is one `flui build` did not write,
/// and the failure to read or write one.
pub(crate) fn sync(project: &Path) -> BuildResult<Vec<PathBuf>> {
    let resources = android_resources::directory(project);
    let name = REFERENCE.trim_start_matches("@style/");
    THEMES
        .into_iter()
        .map(|(directory, parent)| {
            let path = resources.join(directory).join("flui_theme.xml");
            android_resources::write(
                &path,
                android_resources::xml(&format!(
                    "<resources>\n    <style name=\"{name}\" parent=\"{parent}\" />\n</resources>\n"
                ))
                .as_bytes(),
            )?;
            Ok(path)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::error::BuildError;

    /// The theme the manifest names exists for light and for dark mode, each
    /// from the system's own, without an action bar.
    #[test]
    fn the_theme_follows_the_devices_dark_mode() {
        let project = tempfile::tempdir().expect("a temporary directory");
        let paths = sync(project.path()).expect("written");
        assert_eq!(sync(project.path()).expect("written again"), paths);
        let styles = paths.iter().map(|path| {
            let text = std::fs::read_to_string(path).expect("the resource");
            let document = roxmltree::Document::parse(&text).expect("the resource is XML");
            let style = document
                .descendants()
                .find(|node| node.has_tag_name("style"))
                .expect("a style");
            let attribute = |name| style.attribute(name).expect("stated").to_owned();
            assert_eq!(format!("@style/{}", attribute("name")), REFERENCE);
            let directory = path.parent().and_then(Path::file_name).expect("a parent");
            (
                directory.to_string_lossy().into_owned(),
                attribute("parent"),
            )
        });
        assert_eq!(
            styles.collect::<Vec<_>>(),
            [
                (
                    "values".to_owned(),
                    "@android:style/Theme.DeviceDefault.Light.NoActionBar".to_owned()
                ),
                (
                    "values-night".to_owned(),
                    "@android:style/Theme.DeviceDefault.NoActionBar".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_file_of_the_project_is_left_alone() {
        let project = tempfile::tempdir().expect("a temporary directory");
        let path = sync(project.path()).expect("written").remove(1);
        std::fs::write(&path, "<resources />").expect("the project's own");
        assert!(matches!(
            sync(project.path()),
            Err(BuildError::InvalidConfig { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(&path).expect("kept"),
            "<resources />"
        );
    }
}
