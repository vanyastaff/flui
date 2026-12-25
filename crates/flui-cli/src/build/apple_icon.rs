//! The application's icon in an iOS bundle: an asset catalog Xcode's `actool`
//! compiles from the one PNG `flui.toml` names (`app_icon`).
//!
//! App Store Connect refuses a bundle whose `Info.plist` names no icon in an
//! asset catalog (ITMS-90713), and the Home Screen shows such a bundle blank.
//! `actool` writes `Assets.car` and the few loose files older readers want
//! beside it, scales each size from the one picture, and states the
//! `Info.plist` keys that name them.

use std::ffi::OsString;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::build::app_icon::{AppIcon, SIDE};
use crate::build::error::{BuildError, BuildResult};
use crate::build::ios_sdk::IosSdk;
use crate::build::staging::RunTool;

/// The icon's name in the catalog, which `CFBundleIconName` states.
const ICON: &str = "AppIcon";

/// Compile `icon` into `bundle`, the staged `.app` made for `sdk` that runs
/// from iOS `minimum` on, and give the `Info.plist` keys that name it.
/// `scratch` holds what the compiler reads and says.
///
/// # Errors
///
/// A tool fails, or `actool` ends well and compiled no icon, which it does
/// for a catalog it only warns about.
pub(crate) fn compile(
    icon: &AppIcon,
    bundle: &Path,
    sdk: IosSdk,
    minimum: &str,
    scratch: &Path,
    run: &mut RunTool<'_>,
) -> BuildResult<Map<String, Value>> {
    let catalog = scratch.join("Icon.xcassets");
    let icon_set = catalog.join(format!("{ICON}.appiconset"));
    std::fs::create_dir_all(&icon_set)?;
    let png = format!("{ICON}.png");
    icon.write(&icon_set.join(&png))?;
    let info = json!({ "author": "flui", "version": 1 });
    for (directory, contents) in [
        (&catalog, json!({ "info": info })),
        (
            &icon_set,
            json!({
                "images": [{
                    "filename": png,
                    "idiom": "universal",
                    "platform": "ios",
                    "size": format!("{SIDE}x{SIDE}"),
                }],
                "info": info,
            }),
        ),
    ] {
        std::fs::write(directory.join("Contents.json"), contents.to_string())?;
    }

    let keys = scratch.join("icon-keys.plist");
    let said = run("xcrun", &actool_args(&catalog, bundle, sdk, minimum, &keys))?;
    let refused = |missing: &str| {
        BuildError::invalid_config(
            "[app] icon",
            format!(
                "actool compiled no icon ({missing}): {}",
                String::from_utf8_lossy(&said).trim()
            ),
        )
    };
    if !bundle.join("Assets.car").is_file() {
        return Err(refused("no Assets.car"));
    }
    if !keys.is_file() {
        return Err(refused("no Info.plist keys"));
    }
    let json = run(
        "plutil",
        &[
            "-convert".into(),
            "json".into(),
            "-o".into(),
            "-".into(),
            keys.into_os_string(),
        ],
    )?;
    match serde_json::from_slice::<Value>(&json) {
        Ok(Value::Object(keys)) if keys.contains_key("CFBundleIcons") => Ok(keys),
        _ => Err(refused("its Info.plist keys name no CFBundleIcons")),
    }
}

/// `actool`'s arguments, behind `xcrun`: `catalog` compiled into `bundle` for
/// both device families, the `Info.plist` keys written to `keys`.
fn actool_args(
    catalog: &Path,
    bundle: &Path,
    sdk: IosSdk,
    minimum: &str,
    keys: &Path,
) -> Vec<OsString> {
    vec![
        "actool".into(),
        catalog.into(),
        "--compile".into(),
        bundle.into(),
        "--platform".into(),
        sdk.name().into(),
        "--minimum-deployment-target".into(),
        minimum.into(),
        "--target-device".into(),
        "iphone".into(),
        "--target-device".into(),
        "ipad".into(),
        "--app-icon".into(),
        ICON.into(),
        "--output-partial-info-plist".into(),
        keys.into(),
        "--output-format".into(),
        "human-readable-text".into(),
        "--errors".into(),
        "--warnings".into(),
    ]
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::build::app_icon;

    /// What `actool` leaves in the bundle and writes as the keys.
    struct Actool {
        car: bool,
        keys: Option<&'static str>,
    }

    /// Compile the sample icon with a stand-in that acts as `actool` does:
    /// the answer, and each tool's command line.
    fn compile_with(actool: &Actool) -> (BuildResult<Map<String, Value>>, Vec<Vec<String>>) {
        let dir = tempfile::tempdir().expect("a directory");
        let (bundle, scratch) = (dir.path().join("Notes.app"), dir.path().join("scratch"));
        std::fs::create_dir_all(&bundle).expect("the bundle");
        std::fs::create_dir_all(&scratch).expect("the scratch");
        let ran = RefCell::new(Vec::new());
        let answer = compile(
            &app_icon::sample(),
            &bundle,
            IosSdk::Device,
            "15.0",
            &scratch,
            &mut |program, args| {
                let line: Vec<String> = std::iter::once(program.to_owned())
                    .chain(args.iter().map(|arg| arg.to_string_lossy().into_owned()))
                    .map(|arg| arg.replace(&dir.path().display().to_string(), "<dir>"))
                    .collect();
                ran.borrow_mut().push(line);
                if program == "plutil" {
                    return Ok(std::fs::read(args.last().expect("a file"))?);
                }
                let set = scratch.join("Icon.xcassets/AppIcon.appiconset");
                let contents: Value =
                    serde_json::from_slice(&std::fs::read(set.join("Contents.json"))?)
                        .expect("JSON");
                let image = &contents["images"][0];
                assert_eq!(image["size"], "1024x1024");
                assert!(
                    set.join(image["filename"].as_str().expect("a file name"))
                        .is_file()
                );
                if actool.car {
                    std::fs::write(bundle.join("Assets.car"), "car")?;
                }
                if let Some(keys) = actool.keys {
                    std::fs::write(scratch.join("icon-keys.plist"), keys)?;
                }
                Ok(b"warning: the catalog says so".to_vec())
            },
        );
        (answer, ran.into_inner())
    }

    /// `actool` compiles the catalog into the bundle's root for both device
    /// families, and the keys it states are the ones `Info.plist` takes.
    #[test]
    fn the_icon_is_compiled_into_the_bundle() {
        let (keys, ran) = compile_with(&Actool {
            car: true,
            keys: Some(
                r#"{"CFBundleIcons":{"CFBundlePrimaryIcon":{"CFBundleIconName":"AppIcon"}}}"#,
            ),
        });
        assert_eq!(
            keys.expect("the keys")["CFBundleIcons"]["CFBundlePrimaryIcon"]["CFBundleIconName"],
            "AppIcon"
        );
        assert_eq!(
            ran[0].join(" "),
            "xcrun actool <dir>/scratch/Icon.xcassets --compile <dir>/Notes.app --platform \
             iphoneos --minimum-deployment-target 15.0 --target-device iphone --target-device \
             ipad --app-icon AppIcon --output-partial-info-plist \
             <dir>/scratch/icon-keys.plist --output-format human-readable-text --errors \
             --warnings"
        );
    }

    /// An `actool` that ends well without an icon refuses the build with what
    /// it said.
    #[test]
    fn a_catalog_that_compiled_no_icon_is_refused() {
        for (actool, missing) in [
            (
                Actool {
                    car: false,
                    keys: Some(r#"{"CFBundleIcons":{}}"#),
                },
                "Assets.car",
            ),
            (
                Actool {
                    car: true,
                    keys: None,
                },
                "no Info.plist keys",
            ),
            (
                Actool {
                    car: true,
                    keys: Some("{}"),
                },
                "CFBundleIcons",
            ),
        ] {
            let refused = compile_with(&actool).0.expect_err(missing).to_string();
            assert!(
                refused.contains(missing) && refused.contains("the catalog says so"),
                "{missing}: {refused}"
            );
        }
    }
}
