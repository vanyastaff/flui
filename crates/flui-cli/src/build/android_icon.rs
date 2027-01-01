//! The launcher's icon of an Android application, made from `[app] icon`.
//!
//! From Android 8 a launcher cuts its own shape out of an adaptive icon of two
//! layers, 108dp square, of which it shows the middle 72dp
//! ([format](https://developer.android.com/develop/ui/views/launch/icon_design_adaptive)).
//! The picture fills those 72dp, as it fills the shape every other system cuts
//! out of it, and around it, where an effect of the launcher may move the
//! layers, is the colour of its edge. An earlier Android shows the picture as
//! it is. Android 12 shows the same icon while the application starts.

use std::path::{Path, PathBuf};

use crate::build::android_resources as resources;
use crate::build::app_icon::{AppIcon, IconSide};
use crate::build::error::BuildResult;

/// The value of the manifest's `android:icon`.
pub(crate) const REFERENCE: &str = "@mipmap/flui_icon";

/// The icon of Android 8 and later.
const ADAPTIVE: &str = "mipmap-anydpi-v26/flui_icon.xml";
/// The colour around the picture, and the icon of an earlier Android.
const VALUES: &str = "values/flui_icon.xml";

/// Each density and the pixels of the picture's 72dp in it.
const PICTURES: [(&str, IconSide); 5] = [
    ("mdpi", IconSide::new(72)),
    ("hdpi", IconSide::new(108)),
    ("xhdpi", IconSide::new(144)),
    ("xxhdpi", IconSide::new(216)),
    ("xxxhdpi", IconSide::new(288)),
];

fn picture_file(density: &str) -> String {
    format!("mipmap-{density}/flui_icon_picture.png")
}

/// Bring the icon's files of the project at `project` in line with `icon`,
/// and remove them where the application names none; the paths of those there
/// are.
///
/// # Errors
///
/// [`BuildError::InvalidConfig`](crate::build::error::BuildError::InvalidConfig)
/// when one is a file `flui build` did not write, and the failure to write or
/// remove one.
pub(crate) fn sync(project: &Path, icon: Option<&AppIcon>) -> BuildResult<Vec<PathBuf>> {
    let directory = resources::directory(project);
    let Some(icon) = icon else {
        let pictures = PICTURES.map(|(density, _)| picture_file(density));
        for file in [ADAPTIVE, VALUES]
            .into_iter()
            .map(str::to_owned)
            .chain(pictures)
        {
            resources::remove(&directory.join(file))?;
        }
        return Ok(Vec::new());
    };

    let mut written = Vec::new();
    // (108 - 72) / 2 of 108: what lies outside the shape on each side.
    let adaptive = resources::xml(
        "<adaptive-icon xmlns:android=\"http://schemas.android.com/apk/res/android\">\n    \
         <background android:drawable=\"@color/flui_icon_edge\" />\n    \
         <foreground>\n        \
         <inset android:drawable=\"@mipmap/flui_icon_picture\" android:inset=\"16.6667%\" />\n    \
         </foreground>\n</adaptive-icon>\n",
    );
    let [red, green, blue] = icon.edge_colour();
    let values = resources::xml(&format!(
        "<resources>\n    \
         <color name=\"flui_icon_edge\">#{red:02X}{green:02X}{blue:02X}</color>\n    \
         <item type=\"mipmap\" name=\"flui_icon\">@mipmap/flui_icon_picture</item>\n\
         </resources>\n",
    ));
    for (file, text) in [(VALUES, values), (ADAPTIVE, adaptive)] {
        let path = directory.join(file);
        resources::write(&path, text.as_bytes())?;
        written.push(path);
    }
    for (density, side) in PICTURES {
        let path = directory.join(picture_file(density));
        resources::write(&path, &icon.scaled_with_comment(side, resources::GENERATED))?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::app_icon;

    /// Every file the icon takes is there with the picture at the size its
    /// density shows 72dp at, in the edge's colour; without an icon in
    /// `flui.toml` none is left for Gradle to pack.
    #[test]
    fn the_launcher_gets_the_picture_at_every_density() {
        let project = tempfile::tempdir().expect("a project");
        let icon = app_icon::sample();
        let written = sync(project.path(), Some(&icon)).expect("written");
        assert_eq!(sync(project.path(), Some(&icon)).expect("again"), written);

        let root = resources::directory(project.path());
        let sides: Vec<_> = ["mdpi", "hdpi", "xhdpi", "xxhdpi", "xxxhdpi"]
            .into_iter()
            .map(|density| {
                let png = std::fs::read(root.join(picture_file(density))).expect("a picture");
                image::load_from_memory(&png)
                    .expect("a PNG")
                    .to_rgb8()
                    .width()
            })
            .collect();
        assert_eq!(sides, [72, 108, 144, 216, 288]);
        let values = std::fs::read_to_string(root.join(VALUES)).expect("the values");
        assert!(values.contains("#125BD6"), "{values}");
        for file in [VALUES, ADAPTIVE] {
            let text = std::fs::read_to_string(root.join(file)).expect("the resource");
            roxmltree::Document::parse(&text).expect("the resource is XML");
        }

        assert_eq!(
            sync(project.path(), None).expect("removed"),
            <[PathBuf; 0]>::default()
        );
        for path in written {
            assert!(!path.exists(), "{}", path.display());
        }
    }

    /// A file of these names that the application made is never taken away, nor written over, where a build
    /// left the others too.
    #[test]
    fn a_file_of_the_applications_own_stays() {
        let icon = app_icon::sample();
        for built_before in [false, true] {
            for file in [VALUES.to_owned(), ADAPTIVE.to_owned(), picture_file("hdpi")] {
                let project = tempfile::tempdir().expect("a project");
                if built_before {
                    sync(project.path(), Some(&icon)).expect("written");
                }
                let own = resources::directory(project.path()).join(&file);
                std::fs::create_dir_all(own.parent().expect("a directory")).expect("made");
                std::fs::write(&own, b"<resources />").expect("a file");
                sync(project.path(), Some(&icon)).expect_err("not the build's file");
                sync(project.path(), None).expect("nothing of the application's to remove");
                assert_eq!(
                    std::fs::read(&own).expect("it is there"),
                    b"<resources />",
                    "{file}"
                );
            }
        }
    }

    /// A build that finds some of its files gone writes them again.
    #[test]
    fn a_file_taken_away_comes_back() {
        let icon = app_icon::sample();
        let project = tempfile::tempdir().expect("a project");
        let written = sync(project.path(), Some(&icon)).expect("written");
        for file in &written {
            std::fs::remove_file(file).expect("taken away");
            sync(project.path(), Some(&icon)).expect("written again");
            assert!(file.exists(), "{}", file.display());
        }
    }
}
