//! The application's icon and launch colour in an iOS bundle: an asset catalog
//! Xcode's `actool` compiles from the one PNG (`app_icon`) and the colours
//! (`launch_color`) `flui.toml` names.
//!
//! App Store Connect refuses a bundle whose `Info.plist` names no icon in an
//! asset catalog (ITMS-90713), and the Home Screen shows such a bundle blank.
//! `actool` writes `Assets.car` and the few loose files older readers want
//! beside it, scales each size from the one picture, and states the
//! `Info.plist` keys that name them. The launch screen takes a colour by its
//! name in the catalog alone (`UILaunchScreen`'s `UIColorName`).

use std::ffi::OsString;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::build::app_icon::{AppIcon, SIDE};
use crate::build::error::{BuildError, BuildResult};
use crate::build::ios_sdk::IosSdk;
use crate::build::staging::RunTool;
use crate::launch_color::{LaunchColor, OpaqueColor};

/// The icon's name in the catalog, which `CFBundleIconName` states.
const ICON: &str = "AppIcon";

/// The launch colour's name in the catalog. `flui-native` gives the window the
/// same colour until its first frame and looks it up by this name
/// (`window::apple::ios::native_views`).
pub(crate) const LAUNCH_COLOR: &str = "FluiLaunchColor";

/// What a catalog is compiled from.
#[derive(Clone, Copy)]
pub(crate) struct Assets<'a> {
    pub(crate) icon: Option<&'a AppIcon>,
    pub(crate) launch_color: Option<&'a LaunchColor>,
}

/// Compile `assets` into `bundle`, the staged `.app` made for `sdk` that runs
/// from iOS `minimum` on, and give the `Info.plist` keys that name them; none
/// are compiled for an application that names neither. `scratch` holds what
/// the compiler reads and says.
///
/// # Errors
///
/// A tool fails, or `actool` ends well and compiled nothing, which it does
/// for a catalog it only warns about.
pub(crate) fn compile(
    assets: Assets<'_>,
    bundle: &Path,
    sdk: IosSdk,
    minimum: &str,
    scratch: &Path,
    run: &mut RunTool<'_>,
) -> BuildResult<Map<String, Value>> {
    if assets.icon.is_none() && assets.launch_color.is_none() {
        return Ok(Map::new());
    }
    let catalog = scratch.join("Flui.xcassets");
    let info = json!({ "author": "flui", "version": 1 });
    write_contents(&catalog, &json!({ "info": info }))?;
    if let Some(icon) = assets.icon {
        let icon_set = catalog.join(format!("{ICON}.appiconset"));
        let png = format!("{ICON}.png");
        write_contents(
            &icon_set,
            &json!({
                "images": [{
                    "filename": png,
                    "idiom": "universal",
                    "platform": "ios",
                    "size": format!("{SIDE}x{SIDE}"),
                }],
                "info": info,
            }),
        )?;
        icon.write(&icon_set.join(&png))?;
    }
    if let Some(LaunchColor { light, dark }) = assets.launch_color {
        write_contents(
            &catalog.join(format!("{LAUNCH_COLOR}.colorset")),
            &json!({
                "colors": [
                    { "idiom": "universal", "color": srgb(*light) },
                    {
                        "idiom": "universal",
                        "appearances": [{ "appearance": "luminosity", "value": "dark" }],
                        "color": srgb(*dark),
                    },
                ],
                "info": info,
            }),
        )?;
    }

    let keys = scratch.join("asset-keys.plist");
    let has_icon = assets.icon.is_some();
    let said = run(
        "xcrun",
        &actool_args(&catalog, bundle, sdk, minimum, &keys, has_icon),
    )?;
    let named = if has_icon {
        "[app] icon"
    } else {
        "[app] launch_color"
    };
    let refused = |missing: &str| {
        BuildError::invalid_config(
            named,
            format!(
                "actool compiled no asset catalog ({missing}): {}",
                String::from_utf8_lossy(&said).trim()
            ),
        )
    };
    if !bundle.join("Assets.car").is_file() {
        return Err(refused("no Assets.car"));
    }
    let mut stated = Map::new();
    if assets.launch_color.is_some() {
        stated.insert(
            "UILaunchScreen".to_owned(),
            json!({ "UIColorName": LAUNCH_COLOR }),
        );
    }
    if !has_icon {
        return Ok(stated);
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
        Ok(Value::Object(keys)) if keys.contains_key("CFBundleIcons") => {
            stated.extend(keys);
            Ok(stated)
        }
        _ => Err(refused("its Info.plist keys name no CFBundleIcons")),
    }
}

/// Make `directory` of a catalog, described by `contents`.
fn write_contents(directory: &Path, contents: &Value) -> BuildResult<()> {
    std::fs::create_dir_all(directory)?;
    Ok(std::fs::write(
        directory.join("Contents.json"),
        contents.to_string(),
    )?)
}

/// `color` as a catalog writes one.
fn srgb(color: OpaqueColor) -> Value {
    let [red, green, blue] = color.channels().map(|channel| format!("0x{channel:02X}"));
    json!({
        "color-space": "srgb",
        "components": { "red": red, "green": green, "blue": blue, "alpha": "1.000" },
    })
}

/// `actool`'s arguments, behind `xcrun`: `catalog` compiled into `bundle` for
/// both device families, the `Info.plist` keys written to `keys`.
fn actool_args(
    catalog: &Path,
    bundle: &Path,
    sdk: IosSdk,
    minimum: &str,
    keys: &Path,
    has_icon: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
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
    ];
    if has_icon {
        args.extend(["--app-icon".into(), ICON.into()]);
    }
    args.extend([
        "--output-partial-info-plist".into(),
        keys.into(),
        "--output-format".into(),
        "human-readable-text".into(),
        "--errors".into(),
        "--warnings".into(),
    ]);
    args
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
            Assets {
                icon: Some(&app_icon::sample()),
                launch_color: None,
            },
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
                let set = scratch.join("Flui.xcassets/AppIcon.appiconset");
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
                    std::fs::write(scratch.join("asset-keys.plist"), keys)?;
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
            "xcrun actool <dir>/scratch/Flui.xcassets --compile <dir>/Notes.app --platform \
             iphoneos --minimum-deployment-target 15.0 --target-device iphone --target-device \
             ipad --app-icon AppIcon --output-partial-info-plist \
             <dir>/scratch/asset-keys.plist --output-format human-readable-text --errors \
             --warnings"
        );
    }

    /// A launch colour is a colour of each mode in the catalog, and the launch
    /// screen names it; an application without an icon compiles it alone.
    #[test]
    fn the_launch_colour_is_compiled_into_the_bundle() {
        let dir = tempfile::tempdir().expect("a directory");
        let compile_for = |launch_color: Option<&LaunchColor>| {
            let mut ran = Vec::new();
            let assets = Assets {
                icon: None,
                launch_color,
            };
            let keys = compile(
                assets,
                dir.path(),
                IosSdk::Device,
                "15.0",
                dir.path(),
                &mut |program, args| {
                    ran.push((program.to_owned(), args.contains(&"--app-icon".into())));
                    std::fs::write(dir.path().join("Assets.car"), "car")?;
                    Ok(Vec::new())
                },
            );
            (Value::Object(keys.expect("the keys")), ran)
        };
        assert_eq!(compile_for(None), (json!({}), Vec::new()));
        assert_eq!(
            compile_for(Some(&crate::launch_color::sample())),
            (
                json!({ "UILaunchScreen": { "UIColorName": LAUNCH_COLOR } }),
                vec![("xcrun".to_owned(), false)]
            )
        );
        let set = format!("Flui.xcassets/{LAUNCH_COLOR}.colorset/Contents.json");
        let contents = std::fs::read(dir.path().join(set)).expect("the colour");
        let contents: Value = serde_json::from_slice(&contents).expect("JSON");
        let components = |at: usize| contents["colors"][at]["color"]["components"].clone();
        assert_eq!(
            components(0),
            json!({ "red": "0xFA", "green": "0xF7", "blue": "0xF2", "alpha": "1.000" })
        );
        assert_eq!(
            contents["colors"][1]["appearances"],
            json!([{ "appearance": "luminosity", "value": "dark" }])
        );
        assert_eq!(components(1)["blue"], "0x20");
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
