//! The theme of an Android application as the resource its manifest names: the
//! system's light one, and its dark one while the device is in dark mode.
//!
//! The system draws with it what FLUI does not: the window before the first
//! frame, and the dialogs it builds for the application. The framework names no
//! theme without an action bar that follows the device, so the package carries
//! a style of its own, which `values-night` answers for dark mode. It states
//! `[app] launch_color` where the application has one.

use std::path::{Path, PathBuf};

use crate::build::android_resources;
use crate::build::error::BuildResult;
use crate::launch_color::{LaunchColor, OpaqueColor};

/// The value of the manifest's `android:theme`.
pub(crate) const REFERENCE: &str = "@style/FluiTheme";

/// Each resource directory and the system theme its style stands for: light,
/// then dark mode.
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

/// The colour behind the application's window until its first frame, and of
/// the screen Android 12 shows before that window. The marks of the system's
/// bars are dark or light as the colour needs, whatever the mode. `aapt2`
/// moves each attribute an earlier Android does not know into a style of its
/// own (`values-v27`, `values-v31`).
fn launch_items(color: OpaqueColor) -> String {
    let dark_marks = !color.is_dark();
    [
        ("windowBackground", color.to_string()),
        ("windowSplashScreenBackground", color.to_string()),
        ("windowLightStatusBar", dark_marks.to_string()),
        ("windowLightNavigationBar", dark_marks.to_string()),
    ]
    .map(|(name, value)| format!("        <item name=\"android:{name}\">{value}</item>\n"))
    .concat()
}

/// Write the theme into the project at `project`, where an application's own
/// resources stand; the paths of its files.
///
/// # Errors
///
/// [`BuildError::InvalidConfig`] when a file is one `flui build` did not write,
/// and the failure to read or write one.
pub(crate) fn sync(project: &Path, launch: Option<&LaunchColor>) -> BuildResult<Vec<PathBuf>> {
    let resources = android_resources::directory(project);
    let name = REFERENCE.trim_start_matches("@style/");
    let colors = launch.map_or([None; 2], |launch| [Some(launch.light), Some(launch.dark)]);
    THEMES
        .into_iter()
        .zip(colors)
        .map(|((directory, parent), color)| {
            let path = resources.join(directory).join("flui_theme.xml");
            let items = color.map_or_else(String::new, launch_items);
            android_resources::write(
                &path,
                android_resources::xml(&format!(
                    "<resources>\n    <style name=\"{name}\" parent=\"{parent}\">\n{items}    </style>\n</resources>\n"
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
        let paths = sync(project.path(), None).expect("written");
        assert_eq!(sync(project.path(), None).expect("written again"), paths);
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

    /// Each mode's style states its own launch colour, and the marks of the
    /// system's bars show on it: a light mode may start dark.
    #[test]
    fn the_theme_states_the_launch_colour_of_each_mode() {
        let project = tempfile::tempdir().expect("a temporary directory");
        let items = |launch: &LaunchColor| {
            let paths = sync(project.path(), Some(launch)).expect("written");
            paths
                .iter()
                .map(|path| {
                    let text = std::fs::read_to_string(path).expect("the resource");
                    let document = roxmltree::Document::parse(&text).expect("the resource is XML");
                    document
                        .descendants()
                        .filter(|node| node.has_tag_name("item"))
                        .map(|item| {
                            let name = item.attribute("name").expect("a name");
                            format!(
                                "{}={}",
                                name.trim_start_matches("android:"),
                                item.text().expect("a value")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect::<Vec<_>>()
        };
        let light = "windowBackground=#faf7f2 windowSplashScreenBackground=#faf7f2 \
                     windowLightStatusBar=true windowLightNavigationBar=true";
        let dark = "windowBackground=#0b1220 windowSplashScreenBackground=#0b1220 \
                    windowLightStatusBar=false windowLightNavigationBar=false";
        let each = crate::launch_color::sample();
        assert_eq!(items(&each), [light, dark]);
        let one = LaunchColor {
            light: each.dark,
            ..each
        };
        assert_eq!(items(&one), [dark, dark]);
    }
    #[test]
    fn a_file_of_the_project_is_left_alone() {
        let project = tempfile::tempdir().expect("a temporary directory");
        let path = sync(project.path(), None).expect("written").remove(1);
        std::fs::write(&path, "<resources />").expect("the project's own");
        assert!(matches!(
            sync(project.path(), None),
            Err(BuildError::InvalidConfig { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(&path).expect("kept"),
            "<resources />"
        );
    }
}
