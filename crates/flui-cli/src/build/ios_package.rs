//! Native library delivery without a consumer Xcode project.
use crate::build::app_version::PackageNumbers;
use crate::build::apple_signing::{BundlePlatform, Plan};
use crate::build::error::{BuildError, BuildResult};
use crate::build::ios_sdk::IosSdk;
use crate::build::staging::{CancelToken, Publication, tree_bytes};
use crate::build::{BuildArtifacts, BuilderContext, FinalArtifacts, Platform};
use crate::declarations::{Build, Declarations};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, File},
    io::{BufReader, Read},
    path::{Component, Path, PathBuf},
};

fn invalid(reason: impl Into<String>) -> BuildError {
    BuildError::invalid_config("iOS delivery", reason.into())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Variant {
    Device,
    Simulator,
}
impl Variant {
    fn name(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Simulator => "simulator",
        }
    }
}
struct Group {
    variant: Variant,
    inputs: Vec<(String, PathBuf)>,
}
fn plan(targets: &[String], paths: &[PathBuf]) -> BuildResult<Vec<Group>> {
    if targets.is_empty() || targets.len() != paths.len() {
        return Err(invalid(
            "requested triples must have exactly one archive each",
        ));
    }
    let mut groups: BTreeMap<Variant, Vec<(String, PathBuf)>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (target, path) in targets.iter().zip(paths) {
        let (variant, arch) = match target.as_str() {
            "aarch64-apple-ios" => (Variant::Device, "arm64"),
            "aarch64-apple-ios-sim" => (Variant::Simulator, "arm64"),
            "x86_64-apple-ios" => (Variant::Simulator, "x86_64"),
            _ => return Err(invalid(format!("unsupported iOS library target {target}"))),
        };
        if !seen.insert((variant, arch)) {
            return Err(invalid("duplicate platform/architecture slice"));
        }
        let path = path.canonicalize()?;
        if !path.is_file() {
            return Err(invalid("archive input must be a regular file"));
        }
        groups.entry(variant).or_default().push((arch.into(), path));
    }
    Ok(groups
        .into_iter()
        .map(|(variant, inputs)| Group { variant, inputs })
        .collect())
}

pub(crate) async fn package(
    ctx: &BuilderContext,
    artifacts: &BuildArtifacts,
) -> BuildResult<FinalArtifacts> {
    let Platform::Ios { targets } = &ctx.platform else {
        return Err(invalid("expected iOS targets"));
    };
    let groups = plan(targets, &artifacts.rust_libs)?;
    let output = ctx.output_dir.clone();
    let cancel = CancelToken::default();
    let _guard = cancel.cancel_on_drop();
    // A dropped async waiter does not abort a running blocking operation. The
    // worker retains its child and scratch until termination is observed.
    tokio::task::spawn_blocking(move || build(groups, &output, cancel))
        .await
        .map_err(|error| invalid(format!("packaging worker failed: {error}")))?
}

fn build(groups: Vec<Group>, output: &Path, cancel: CancelToken) -> BuildResult<FinalArtifacts> {
    let destination = output.join("flui.xcframework");
    fs::create_dir_all(output)?;
    let parent = output.canonicalize()?;
    let mut work = Publication::begin(&parent, "flui.xcframework", Some(cancel))?;
    let mut libraries = BTreeMap::new();
    for group in &groups {
        for (arch, input) in &group.inputs {
            let bytes = work.run(
                "xcrun",
                &["lipo".into(), "-archs".into(), input.as_os_str().into()],
            )?;
            let text = String::from_utf8(bytes).map_err(|error| invalid(error.to_string()))?;
            if text.split_whitespace().collect::<Vec<_>>() != [arch.as_str()] {
                return Err(invalid(format!(
                    "archive {} does not contain exactly {arch}",
                    input.display()
                )));
            }
        }
        let directory = work.path().join(group.variant.name());
        fs::create_dir(&directory)?;
        let library = directory.join("libflui.a");
        if group.inputs.len() == 1 {
            fs::copy(&group.inputs[0].1, &library)?;
        } else {
            let mut args: Vec<OsString> = vec!["lipo".into(), "-create".into()];
            args.extend(group.inputs.iter().map(|(_, path)| path.as_os_str().into()));
            args.extend(["-output".into(), library.as_os_str().into()]);
            work.run("xcrun", &args)?;
        }
        libraries.insert(group.variant, library);
    }
    let staged = work.path().join("flui.xcframework");
    let mut args: Vec<OsString> = vec!["-create-xcframework".into()];
    for path in libraries.values() {
        args.extend(["-library".into(), path.as_os_str().into()]);
    }
    args.extend(["-output".into(), staged.as_os_str().into()]);
    work.run("xcodebuild", &args)?;
    let plist = work.run(
        "plutil",
        &[
            "-convert".into(),
            "json".into(),
            "-o".into(),
            "-".into(),
            staged.join("Info.plist").into_os_string(),
        ],
    )?;
    let metadata = serde_json::from_slice(&plist)
        .map_err(|error| invalid(format!("invalid XCFramework plist: {error}")))?;
    validate(&staged, &metadata, &groups, &libraries)?;
    let size_bytes = tree_bytes(&staged)?;
    work.publish(&staged)?;
    Ok(FinalArtifacts {
        app_binary: destination,
        size_bytes,
    })
}
fn checked_child(root: &Path, value: &str) -> BuildResult<PathBuf> {
    let path = Path::new(value);
    if value.is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(invalid(
            "XCFramework reference must be a relative normal path",
        ));
    }
    let mut child = root.to_path_buf();
    for part in path.components() {
        child.push(part);
        if fs::symlink_metadata(&child)?.file_type().is_symlink() {
            return Err(invalid("XCFramework references a symlink"));
        }
    }
    Ok(child)
}
fn validate(
    root: &Path,
    metadata: &serde_json::Value,
    groups: &[Group],
    libraries: &BTreeMap<Variant, PathBuf>,
) -> BuildResult<()> {
    let entries = metadata["AvailableLibraries"]
        .as_array()
        .ok_or_else(|| invalid("missing XCFramework libraries"))?;
    if entries.len() != groups.len() {
        return Err(invalid("XCFramework variant count mismatch"));
    }
    let mut seen = BTreeSet::new();
    for entry in entries {
        if entry["SupportedPlatform"] != "ios" {
            return Err(invalid("XCFramework platform is not iOS"));
        }
        let variant = match entry.get("SupportedPlatformVariant") {
            None => Variant::Device,
            Some(value) if value == "simulator" => Variant::Simulator,
            _ => return Err(invalid("unsupported XCFramework variant")),
        };
        if !seen.insert(variant) {
            return Err(invalid("duplicate XCFramework variant"));
        }
        let group = groups
            .iter()
            .find(|group| group.variant == variant)
            .ok_or_else(|| invalid("unexpected XCFramework variant"))?;
        let arches = entry["SupportedArchitectures"]
            .as_array()
            .ok_or_else(|| invalid("missing architectures"))?;
        let actual: BTreeSet<_> = arches
            .iter()
            .map(|arch| arch.as_str().ok_or_else(|| invalid("invalid architecture")))
            .collect::<BuildResult<_>>()?;
        let expected: BTreeSet<_> = group.inputs.iter().map(|(arch, _)| arch.as_str()).collect();
        if actual != expected || actual.len() != arches.len() {
            return Err(invalid("XCFramework architectures mismatch"));
        }
        let id = entry["LibraryIdentifier"]
            .as_str()
            .ok_or_else(|| invalid("missing library identifier"))?;
        let name = entry["LibraryPath"]
            .as_str()
            .ok_or_else(|| invalid("missing library path"))?;
        let directory = checked_child(root, id)?;
        let file = checked_child(&directory, name)?;
        if !file.is_file() {
            return Err(invalid("XCFramework library is not a file"));
        }
        if !same_bytes(&file, &libraries[&variant])? {
            return Err(invalid(
                "XCFramework library does not match requested platform slice",
            ));
        }
    }
    Ok(())
}
fn same_bytes(a: &Path, b: &Path) -> BuildResult<bool> {
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    let mut a = BufReader::new(File::open(a)?);
    let mut b = BufReader::new(File::open(b)?);
    let mut left = [0; 8192];
    let mut right = [0; 8192];
    loop {
        let count = a.read(&mut left)?;
        b.read_exact(&mut right[..count])?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
        if count == 0 {
            return Ok(true);
        }
    }
}

/// Application delivery uses the same child/scratch/publication ownership as libraries.
pub(crate) async fn package_application(
    ctx: &BuilderContext,
    artifacts: &BuildArtifacts,
    executable: &Path,
) -> BuildResult<FinalArtifacts> {
    let Platform::Ios { targets } = &ctx.platform else {
        return Err(invalid("expected iOS application target"));
    };
    if targets.len() != 1 {
        return Err(invalid("an application requires exactly one iOS target"));
    }
    let triple = targets[0].clone();
    let bundle = if let Some(bundle) = &ctx.bundle {
        bundle.clone()
    } else {
        let package = artifacts.package.as_ref().ok_or_else(|| {
            invalid("application bundle metadata or Cargo package metadata is required")
        })?;
        crate::build::AppBundle::new(
            &package.name,
            crate::app_id::AppId::unconfigured(&package.name).apple_bundle_id(),
        )
    };
    let numbers = bundle.package_numbers(artifacts.package.as_ref(), ctx.profile)?;
    validate_bundle(&bundle)?;
    let executable = executable.canonicalize()?;
    if !executable.is_file() {
        return Err(invalid("application executable must be a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&executable)?.permissions().mode() & 0o111 == 0 {
            return Err(invalid("application binary is not executable"));
        }
    }
    let output = ctx.output_dir.clone();
    let app_privacy = ctx
        .workspace_root
        .join("platforms")
        .join("ios")
        .join(PRIVACY_MANIFEST);
    let app_dir = ctx.workspace_root.clone();
    // Refused before any tool runs: a project whose assets no bundle can carry.
    let assets = crate::build::assets::of_project(&ctx.workspace_root)?;
    let built = artifacts.package.clone();
    let signing = ctx.apple_signing.clone();
    let cancel = CancelToken::default();
    let _guard = cancel.cancel_on_drop();
    tokio::task::spawn_blocking(move || {
        let (arch, platform) = match triple.as_str() {
            "aarch64-apple-ios" => ("arm64", "IOS"),
            "aarch64-apple-ios-sim" => ("arm64", "IOSSIMULATOR"),
            "x86_64-apple-ios" => ("x86_64", "IOSSIMULATOR"),
            _ => return Err(invalid(format!("unsupported application target {triple}"))),
        };
        // What the bundle's manifests state, from the crates the executable
        // links: those of the member the build compiled.
        let declarations = Declarations::collect(
            Build::at(&app_dir).of_built(built.as_ref()),
            &[triple.as_str()],
        )?;
        crate::build::apple_opening::warn_about_types_only_a_linked_crate_declares(&declarations);
        let filename = format!("{}.app", bundle.name);
        let destination = output.join(&filename);
        fs::create_dir_all(&output)?;
        let parent = output.canonicalize()?;
        let mut work = Publication::begin(&parent, &filename, Some(cancel))?;
        let architectures = work.run(
            "xcrun",
            &[
                "lipo".into(),
                "-archs".into(),
                executable.as_os_str().into(),
            ],
        )?;
        if String::from_utf8_lossy(&architectures)
            .split_whitespace()
            .collect::<Vec<_>>()
            != [arch]
        {
            return Err(invalid(
                "application Mach-O architecture does not match target",
            ));
        }
        let header = work.run(
            "xcrun",
            &[
                "vtool".into(),
                "-show-build".into(),
                executable.as_os_str().into(),
            ],
        )?;
        let minimum = macho_minimum(&String::from_utf8_lossy(&header), platform)?;
        let staged = work.path().join(&filename);
        fs::create_dir(&staged)?;
        fs::copy(&executable, staged.join("flui_app"))?;
        let mut plist =
            application_info_plist(&bundle, &numbers, &minimum, platform, &declarations);
        let sdk = if platform == "IOS" {
            IosSdk::Device
        } else {
            IosSdk::Simulator
        };
        plist
            .as_object_mut()
            .expect("BUG: an Info.plist is a dictionary")
            .extend(toolchain_keys(&bundle, &staged, sdk, &minimum, &mut work)?);
        let info = staged.join("Info.plist");
        fs::write(
            &info,
            serde_json::to_vec(&plist).map_err(|error| invalid(error.to_string()))?,
        )?;
        work.run(
            "plutil",
            &["-convert".into(), "xml1".into(), info.into_os_string()],
        )?;
        let declared = if app_privacy.is_file() {
            let json = work.run(
                "plutil",
                &[
                    "-convert".into(),
                    "json".into(),
                    "-o".into(),
                    "-".into(),
                    app_privacy.as_os_str().into(),
                ],
            )?;
            Some(
                serde_json::from_slice(&json)
                    .map_err(|error| invalid(format!("{}: {error}", app_privacy.display())))?,
            )
        } else {
            None
        };
        let privacy = staged.join(PRIVACY_MANIFEST);
        fs::write(
            &privacy,
            serde_json::to_vec(&privacy_manifest(declared, &declarations)?)
                .map_err(|error| invalid(error.to_string()))?,
        )?;
        work.run(
            "plutil",
            &["-convert".into(), "xml1".into(), privacy.into_os_string()],
        )?;
        // The bundle's root is its resources on iOS (ADR-0384 §3).
        crate::build::assets::stage(&assets, &staged)?;
        crate::build::apple_languages::stage(
            bundle.languages.as_ref(),
            bundle.shown_name(),
            &staged,
        )?;
        // Signed in the scratch, so a bundle whose signing fails is never
        // published.
        let platform = if platform == "IOS" {
            BundlePlatform::Ios
        } else {
            BundlePlatform::IosSimulator
        };
        let plan = signing.unwrap_or_else(|| Plan::unconfigured(platform));
        let scratch = work.path().to_path_buf();
        plan.sign(
            &staged,
            &bundle.identifier,
            &declarations,
            &scratch,
            &mut |program, args| work.run(program, args),
        )?;
        let size_bytes = tree_bytes(&staged)?;
        work.publish(&staged)?;
        Ok(FinalArtifacts {
            app_binary: destination,
            size_bytes,
        })
    })
    .await
    .map_err(|error| invalid(format!("application packaging worker failed: {error}")))?
}

/// The `Info.plist` keys Xcode's tools state of the bundle staged at
/// `staged` for `sdk`: its icon, compiled into it when `flui.toml` names one,
/// and in a device bundle, the one App Store Connect reads, the SDK.
fn toolchain_keys(
    bundle: &crate::build::AppBundle,
    staged: &Path,
    sdk: IosSdk,
    minimum: &str,
    work: &mut Publication,
) -> BuildResult<serde_json::Map<String, serde_json::Value>> {
    let scratch = work.path().to_path_buf();
    let mut run = |program: &str, args: &[OsString]| work.run(program, args);
    let mut keys = match &bundle.icon {
        Some(icon) => {
            crate::build::apple_icon::compile(icon, staged, sdk, minimum, &scratch, &mut run)?
        }
        None => serde_json::Map::new(),
    };
    if sdk == IosSdk::Device {
        keys.extend(sdk.info_plist_keys(&mut run)?);
    }
    Ok(keys)
}
/// The privacy manifest's file name, at the bundle root and in
/// `platforms/ios/` when the application declares its own.
const PRIVACY_MANIFEST: &str = "PrivacyInfo.xcprivacy";

/// The bundle's `PrivacyInfo.xcprivacy`: the required-reason APIs the linked
/// crates declare (`apple.privacy.accessed-apis` of their
/// `[package.metadata.flui.declares]`, ADR-0307), joined with the
/// application's own `platforms/ios/PrivacyInfo.xcprivacy` when it has one
/// (App Store Connect refuses an upload whose binary calls one undeclared).
/// Tracking and collected data are the application's to declare: its values
/// stand, and without them the manifest declares none. Accessed APIs are
/// joined per category, the reasons of both kept.
fn privacy_manifest(
    app: Option<serde_json::Value>,
    declarations: &Declarations,
) -> BuildResult<serde_json::Value> {
    use serde_json::{Map, Value};
    let mut manifest = match app {
        None => Map::new(),
        Some(Value::Object(map)) => map,
        Some(_) => {
            return Err(invalid(format!(
                "platforms/ios/{PRIVACY_MANIFEST} is not a dictionary"
            )));
        }
    };
    manifest
        .entry("NSPrivacyTracking")
        .or_insert(Value::Bool(false));
    for key in ["NSPrivacyTrackingDomains", "NSPrivacyCollectedDataTypes"] {
        manifest
            .entry(key)
            .or_insert_with(|| Value::Array(Vec::new()));
    }
    let mut reasons: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (category, declared) in declarations.apple_accessed_apis() {
        reasons
            .entry(category.as_str().to_owned())
            .or_default()
            .extend(declared.keys().map(|reason| reason.as_str().to_owned()));
    }
    let declared = match manifest.remove("NSPrivacyAccessedAPITypes") {
        None => Vec::new(),
        Some(Value::Array(entries)) => entries,
        Some(_) => {
            return Err(invalid(format!(
                "platforms/ios/{PRIVACY_MANIFEST}: NSPrivacyAccessedAPITypes is not an array"
            )));
        }
    };
    for entry in declared {
        let category = entry["NSPrivacyAccessedAPIType"].as_str().ok_or_else(|| {
            invalid(format!(
                "platforms/ios/{PRIVACY_MANIFEST}: an accessed API names no \
                 NSPrivacyAccessedAPIType"
            ))
        })?;
        let listed = entry["NSPrivacyAccessedAPITypeReasons"]
            .as_array()
            .ok_or_else(|| {
                invalid(format!(
                    "platforms/ios/{PRIVACY_MANIFEST}: {category} lists no \
                     NSPrivacyAccessedAPITypeReasons"
                ))
            })?;
        let set = reasons.entry(category.to_owned()).or_default();
        for reason in listed {
            let reason = reason.as_str().ok_or_else(|| {
                invalid(format!(
                    "platforms/ios/{PRIVACY_MANIFEST}: a reason of {category} is not a string"
                ))
            })?;
            set.insert(reason.to_owned());
        }
    }
    let accessed = reasons
        .into_iter()
        .map(|(category, reasons)| {
            serde_json::json!({
                "NSPrivacyAccessedAPIType": category,
                "NSPrivacyAccessedAPITypeReasons": reasons.into_iter().collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<Value>>();
    manifest.insert(
        "NSPrivacyAccessedAPITypes".to_owned(),
        Value::Array(accessed),
    );
    Ok(Value::Object(manifest))
}

/// The `Info.plist` of an application bundle.
///
/// `CADisableMinimumFrameDurationOnPhone` lets an iPhone with a ProMotion
/// panel run `CADisplayLink` above 60 Hz; without it iOS caps the link there
/// whatever frame-rate range the app asks for.
///
/// `UIApplicationSupportsIndirectInputEvents` makes UIKit report an iPad's
/// trackpad and mouse as an indirect pointer, with its buttons, instead of
/// as a finger.
///
/// What the application opens joins it (`apple_opening`): its URL schemes
/// and file types, from the crates' declarations.
fn application_info_plist(
    bundle: &crate::build::AppBundle,
    numbers: &PackageNumbers,
    minimum: &str,
    platform: &str,
    declarations: &Declarations,
) -> serde_json::Value {
    let mut plist = application_base_plist(bundle, numbers, minimum, platform);
    if let serde_json::Value::Object(keys) = &mut plist {
        keys.extend(crate::build::apple_languages::info_plist_keys(
            bundle.languages.as_ref(),
        ));
        keys.extend(crate::build::apple_opening::info_plist_keys(
            &bundle.identifier,
            declarations,
            crate::build::apple_opening::ApplePlatform::Ios,
        ));
    }
    plist
}

fn application_base_plist(
    bundle: &crate::build::AppBundle,
    numbers: &PackageNumbers,
    minimum: &str,
    platform: &str,
) -> serde_json::Value {
    serde_json::json!({
        "CFBundlePackageType":"APPL", "CFBundleExecutable":"flui_app",
        "CFBundleName":bundle.name, "CFBundleDisplayName":bundle.shown_name(),
        "CFBundleIdentifier":bundle.identifier,
        "CFBundleVersion":numbers.apple_bundle_version,
        "CFBundleShortVersionString":numbers.apple_short_version,
        "FLUIVersion":numbers.as_written,
        "MinimumOSVersion":minimum, "LSRequiresIPhoneOS":true,
        "CFBundleSupportedPlatforms":[if platform == "IOS" {"iPhoneOS"} else {"iPhoneSimulator"}],
        "UIDeviceFamily":[1,2], "UILaunchScreen":{},
        "CADisableMinimumFrameDurationOnPhone":true,
        "UIApplicationSupportsIndirectInputEvents":true,
        "UIApplicationSceneManifest": {
            "UIApplicationSupportsMultipleScenes": false,
            "UISceneConfigurations": {
                "UIWindowSceneSessionRoleApplication": [{
                    "UISceneConfigurationName": "FLUI",
                    "UISceneDelegateClassName": "FluiSceneDelegate"
                }]
            }
        },
        "UISupportedInterfaceOrientations":crate::orientation::AppOrientation::iphone(bundle.orientation),
        // iPad multitasking (Split View, Slide Over, Stage Manager) requires
        // all four orientations unless the application sets
        // `UIRequiresFullScreen`; the key `~ipad` overrides the phone list on
        // an iPad, so the phone list keeps `PortraitUpsideDown` out and
        // `[app] orientation` narrows the phone list alone.
        "UISupportedInterfaceOrientations~ipad":["UIInterfaceOrientationPortrait","UIInterfaceOrientationPortraitUpsideDown","UIInterfaceOrientationLandscapeLeft","UIInterfaceOrientationLandscapeRight"]
    })
}
fn validate_bundle(bundle: &crate::build::AppBundle) -> BuildResult<()> {
    if bundle.name.is_empty()
        || !crate::build::util::xml::is_xml_name_text(&bundle.name)
        || bundle.name.contains(['/', '\\'])
        || !matches!(
            Path::new(&bundle.name)
                .components()
                .collect::<Vec<_>>()
                .as_slice(),
            [Component::Normal(_)]
        )
    {
        return Err(invalid(
            "application name must be one normal filename component",
        ));
    }
    if !bundle.identifier.contains('.')
        || !bundle.identifier.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return Err(invalid(
            "application identifier must contain nonempty dot-separated ASCII alphanumeric/hyphen components",
        ));
    }
    Ok(())
}
fn macho_minimum(text: &str, expected: &str) -> BuildResult<String> {
    let platforms: Vec<_> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("platform "))
        .map(str::trim)
        .collect();
    let minimums: Vec<_> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("minos "))
        .map(str::trim)
        .collect();
    if platforms.len() != 1 || platforms[0] != expected || minimums.len() != 1 {
        return Err(invalid(
            "Mach-O must declare exactly one matching platform and minimum OS",
        ));
    }
    let minimum = minimums[0];
    if minimum.is_empty()
        || minimum.split('.').count() > 3
        || !minimum
            .split('.')
            .all(|part| !part.is_empty() && part.parse::<u32>().is_ok())
    {
        return Err(invalid("invalid Mach-O deployment minimum"));
    }
    Ok(minimum.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn the_info_plist_registers_what_the_application_opens() {
        let bundle = crate::build::AppBundle::new("Notes", "com.example.notes".to_owned());
        let declarations = Declarations::of_table(
            "notes",
            "schema = 3\nurl-schemes = [\"notes\"]\n[[file-types]]\nextension = \"note\"\n\
             mime = \"application/x-notes-note\"\nname = \"Note\"\n",
        );
        let numbers = numbers_of(&bundle, "1.0.0");
        let plist = application_info_plist(&bundle, &numbers, "15.0", "IOS", &declarations);
        assert_eq!(
            plist["CFBundleURLTypes"][0]["CFBundleURLSchemes"],
            serde_json::json!(["notes"])
        );
        assert_eq!(
            plist["CFBundleDocumentTypes"][0]["LSItemContentTypes"],
            serde_json::json!(["com.example.notes.note"])
        );
        assert_eq!(plist["CFBundleIdentifier"], "com.example.notes");
        let plain =
            application_info_plist(&bundle, &numbers, "15.0", "IOS", &Declarations::default());
        assert!(plain.get("CFBundleURLTypes").is_none(), "{plain}");
    }

    /// The numbers `bundle` states for a release build of a package at
    /// `version`.
    fn numbers_of(bundle: &crate::build::AppBundle, version: &str) -> PackageNumbers {
        let package = crate::build::BuiltPackage {
            name: "notes".to_owned(),
            version: version.to_owned(),
            links_dev_dependencies: false,
            required_features: Vec::new(),
        };
        bundle
            .package_numbers(Some(&package), crate::build::Profile::Release)
            .expect("the numbers of a release")
    }

    /// The bundle states the declared build number as `CFBundleVersion` and
    /// the display name as `CFBundleDisplayName`, as the macOS bundle does.
    fn info_plist_states_the_build_number_and_the_display_name() {
        let mut bundle = crate::build::AppBundle::new("notes", "com.example.notes".to_owned());
        bundle.display_name =
            Some(crate::types::DisplayName::try_new("My Notes").expect("a display name"));
        bundle.build =
            Some(crate::build::app_version::BuildNumber::try_new(17).expect("a build number"));
        let numbers = numbers_of(&bundle, "1.4.0-beta.2");
        let plist =
            application_info_plist(&bundle, &numbers, "15.0", "IOS", &Declarations::default());
        for (key, expected) in [
            ("CFBundleVersion", "17"),
            ("CFBundleShortVersionString", "1.4.0"),
            ("FLUIVersion", "1.4.0-beta.2"),
            ("CFBundleName", "notes"),
            ("CFBundleDisplayName", "My Notes"),
        ] {
            assert_eq!(plist[key], expected, "{key}");
        }
    }

    fn info_plist_lifts_the_phone_frame_duration_cap_and_reads_the_pointer() {
        let bundle = crate::build::AppBundle::new("Demo", "dev.flui.demo".to_owned());
        let numbers = numbers_of(&bundle, "1.2.3");
        for platform in ["IOS", "IOSSIMULATOR"] {
            let plist = application_info_plist(
                &bundle,
                &numbers,
                "15.0",
                platform,
                &Declarations::default(),
            );
            assert_eq!(
                plist["CADisableMinimumFrameDurationOnPhone"],
                serde_json::Value::Bool(true),
                "{platform}"
            );
            assert_eq!(plist["MinimumOSVersion"], "15.0", "{platform}");
            assert_eq!(
                plist["UIApplicationSupportsIndirectInputEvents"],
                serde_json::Value::Bool(true),
                "{platform}: a trackpad is a pointer, not a finger"
            );
        }
    }
    fn accessed(manifest: &serde_json::Value) -> Vec<(String, Vec<String>)> {
        manifest["NSPrivacyAccessedAPITypes"]
            .as_array()
            .expect("accessed APIs")
            .iter()
            .map(|entry| {
                (
                    entry["NSPrivacyAccessedAPIType"]
                        .as_str()
                        .expect("category")
                        .to_owned(),
                    entry["NSPrivacyAccessedAPITypeReasons"]
                        .as_array()
                        .expect("reasons")
                        .iter()
                        .map(|reason| reason.as_str().expect("reason").to_owned())
                        .collect(),
                )
            })
            .collect()
    }
    /// What the crates a device build of the `flui` facade links declare:
    /// `flui-native` reads `systemUptime` for UIKit event times (`35F9.1`),
    /// and it and `flui-assets` read file timestamps in the app's container
    /// (`C617.1`).
    fn framework_declarations() -> Declarations {
        let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        Declarations::collect(Build::at(&workspace), &["aarch64-apple-ios"])
            .expect("the facade's declarations")
    }
    fn privacy_manifest_declares_what_flui_calls() {
        let manifest = privacy_manifest(None, &framework_declarations()).expect("manifest");
        assert_eq!(
            manifest["NSPrivacyTracking"],
            serde_json::Value::Bool(false)
        );
        assert_eq!(manifest["NSPrivacyTrackingDomains"], serde_json::json!([]));
        assert_eq!(
            manifest["NSPrivacyCollectedDataTypes"],
            serde_json::json!([])
        );
        assert_eq!(
            accessed(&manifest),
            [
                (
                    "NSPrivacyAccessedAPICategoryFileTimestamp".to_owned(),
                    vec!["C617.1".to_owned()]
                ),
                (
                    "NSPrivacyAccessedAPICategorySystemBootTime".to_owned(),
                    vec!["35F9.1".to_owned()]
                ),
            ]
        );
    }
    fn privacy_manifest_joins_the_applications_own() {
        let app = serde_json::json!({
            "NSPrivacyTracking": true,
            "NSPrivacyTrackingDomains": ["ads.example.com"],
            "NSPrivacyAccessedAPITypes": [
                {
                    "NSPrivacyAccessedAPIType": "NSPrivacyAccessedAPICategoryFileTimestamp",
                    "NSPrivacyAccessedAPITypeReasons": ["3B52.1", "C617.1"],
                },
                {
                    "NSPrivacyAccessedAPIType": "NSPrivacyAccessedAPICategoryUserDefaults",
                    "NSPrivacyAccessedAPITypeReasons": ["CA92.1"],
                },
            ],
        });
        let manifest = privacy_manifest(Some(app), &framework_declarations()).expect("manifest");
        assert_eq!(manifest["NSPrivacyTracking"], serde_json::Value::Bool(true));
        assert_eq!(
            manifest["NSPrivacyTrackingDomains"],
            serde_json::json!(["ads.example.com"])
        );
        assert_eq!(
            manifest["NSPrivacyCollectedDataTypes"],
            serde_json::json!([])
        );
        assert_eq!(
            accessed(&manifest),
            [
                (
                    "NSPrivacyAccessedAPICategoryFileTimestamp".to_owned(),
                    vec!["3B52.1".to_owned(), "C617.1".to_owned()]
                ),
                (
                    "NSPrivacyAccessedAPICategorySystemBootTime".to_owned(),
                    vec!["35F9.1".to_owned()]
                ),
                (
                    "NSPrivacyAccessedAPICategoryUserDefaults".to_owned(),
                    vec!["CA92.1".to_owned()]
                ),
            ]
        );
        for malformed in [
            serde_json::json!(["not a dictionary"]),
            serde_json::json!({"NSPrivacyAccessedAPITypes": {}}),
            serde_json::json!({"NSPrivacyAccessedAPITypes": [{"NSPrivacyAccessedAPITypeReasons": []}]}),
            serde_json::json!({"NSPrivacyAccessedAPITypes": [
                {"NSPrivacyAccessedAPIType": "NSPrivacyAccessedAPICategoryDiskSpace"}
            ]}),
        ] {
            assert!(
                privacy_manifest(Some(malformed.clone()), &Declarations::default()).is_err(),
                "{malformed} was accepted"
            );
        }
    }
    /// The whole `Info.plist` of a fixed project is the golden, so any key
    /// added, dropped or changed shows as a diff: among them the iPad's own
    /// orientation list, which multitasking needs in full. The build writes
    /// the keys as JSON and `plutil` converts them to XML, so the golden is
    /// the same keys rendered as the XML document `plutil` produces.
    #[test]
    fn the_info_plist_matches_its_golden() {
        let mut bundle = crate::build::AppBundle::new("Notes", "com.example.notes".to_owned());
        bundle.display_name =
            Some(crate::types::DisplayName::try_new("My Notes").expect("a display name"));
        bundle.build =
            Some(crate::build::app_version::BuildNumber::try_new(17).expect("a build number"));
        bundle.languages = Some(
            crate::languages::Languages::try_from(vec!["en-US".to_owned(), "ar".to_owned()])
                .expect("languages"),
        );
        let numbers = numbers_of(&bundle, "1.4.0");
        let declarations = Declarations::of_table(
            "notes",
            "schema = 3\nurl-schemes = [\"notes\"]\n[[file-types]]\nextension = \"note\"\n\
             mime = \"application/x-notes-note\"\nname = \"Note\"\n",
        );
        let plist = application_info_plist(&bundle, &numbers, "15.0", "IOS", &declarations);
        let serde_json::Value::Object(keys) = &plist else {
            panic!("the Info.plist is a dictionary");
        };
        insta::assert_snapshot!(
            "ios_info_plist",
            crate::build::apple_opening::plist_xml_document(keys)
        );
    }
    /// The declared way up narrows the iPhone's list. The iPad's keeps the four
    /// its multitasking requires.
    #[test]
    fn an_iphone_starts_the_way_up_the_application_names() {
        use crate::orientation::AppOrientation;

        for (orientation, list) in [
            (
                None,
                &["Portrait", "LandscapeLeft", "LandscapeRight"] as &[_],
            ),
            (Some(AppOrientation::Portrait), &["Portrait"]),
            (
                Some(AppOrientation::Landscape),
                &["LandscapeLeft", "LandscapeRight"],
            ),
        ] {
            let mut bundle = crate::build::AppBundle::new("Notes", "com.example.notes".to_owned());
            bundle.orientation = orientation;
            let plist = application_info_plist(
                &bundle,
                &numbers_of(&bundle, "1.4.0"),
                "15.0",
                "IOS",
                &Declarations::default(),
            );
            let named: Vec<String> = list
                .iter()
                .map(|way| format!("UIInterfaceOrientation{way}"))
                .collect();
            assert_eq!(
                plist["UISupportedInterfaceOrientations"],
                serde_json::json!(named)
            );
            assert_eq!(
                plist["UISupportedInterfaceOrientations~ipad"]
                    .as_array()
                    .map(Vec::len),
                Some(4)
            );
        }
    }
    #[test]
    fn publication_contract() {
        crate::test_cases::run_cases(&[
            (
                "privacy manifest declares what flui calls",
                privacy_manifest_declares_what_flui_calls,
            ),
            (
                "privacy manifest joins the application's own",
                privacy_manifest_joins_the_applications_own,
            ),
            (
                "the info plist registers what the application opens",
                the_info_plist_registers_what_the_application_opens,
            ),
            (
                "info plist lifts the phone frame duration cap and reads the pointer",
                info_plist_lifts_the_phone_frame_duration_cap_and_reads_the_pointer,
            ),
            (
                "info plist states the build number and the display name",
                info_plist_states_the_build_number_and_the_display_name,
            ),
        ]);
    }
}
