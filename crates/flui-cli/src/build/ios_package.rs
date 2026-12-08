//! Native library delivery without a consumer Xcode project.
use crate::build::app_version::PackageNumbers;
use crate::build::apple_signing::{BundlePlatform, Plan};
use crate::build::error::{BuildError, BuildResult};
use crate::build::{BuildArtifacts, BuilderContext, FinalArtifacts, Platform};
use crate::declarations::{Build, Declarations, Selection};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, File},
    io::{BufReader, Read},
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const COMMITTING: u8 = 2;
const TOOL_TIMEOUT: Duration = Duration::from_secs(300);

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

struct CancelOnDrop(Arc<AtomicU8>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let _ = self
            .0
            .compare_exchange(RUNNING, CANCELLED, Ordering::AcqRel, Ordering::Acquire);
    }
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
    let cancelled = Arc::new(AtomicU8::new(RUNNING));
    let _guard = CancelOnDrop(Arc::clone(&cancelled));
    // A dropped async waiter does not abort a running blocking operation. The
    // worker retains its child and scratch until termination is observed.
    tokio::task::spawn_blocking(move || build(groups, &output, cancelled))
        .await
        .map_err(|error| invalid(format!("packaging worker failed: {error}")))?
}

struct Work {
    scratch: Option<tempfile::TempDir>,
    child: Option<Child>,
    cancel: Arc<AtomicU8>,
    serial: usize,
}
impl Work {
    fn new(parent: &Path, cancel: Arc<AtomicU8>) -> BuildResult<Self> {
        Ok(Self {
            scratch: Some(
                tempfile::Builder::new()
                    .prefix(".flui-ios-")
                    .tempdir_in(parent)?,
            ),
            child: None,
            cancel,
            serial: 0,
        })
    }
    fn path(&self) -> &Path {
        self.scratch
            .as_ref()
            .expect("BUG: work owns scratch until preservation")
            .path()
    }
    fn preserve(&mut self) -> PathBuf {
        self.scratch
            .take()
            .expect("BUG: preserve scratch once")
            .keep()
    }
    fn check_cancel(&self) -> BuildResult<()> {
        if self.cancel.load(Ordering::Acquire) == CANCELLED {
            Err(invalid("packaging cancelled before publication"))
        } else {
            Ok(())
        }
    }
    fn stop(&mut self) -> BuildResult<()> {
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        if child.try_wait()?.is_none() {
            // Even a failed kill can race normal exit. Only successful wait
            // proves the child no longer accesses scratch.
            if let Err(error) = child.kill() {
                if child.try_wait()?.is_none() {
                    return Err(error.into());
                }
            } else {
                child.wait()?;
            }
        }
        self.child = None;
        Ok(())
    }
    fn command(&mut self, program: &str, args: &[OsString]) -> BuildResult<Vec<u8>> {
        self.command_with_timeout(program, args, TOOL_TIMEOUT)
    }
    fn command_with_timeout(
        &mut self,
        program: &str,
        args: &[OsString],
        timeout: Duration,
    ) -> BuildResult<Vec<u8>> {
        self.check_cancel()?;
        self.serial += 1;
        let out = self.path().join(format!("stdout-{}", self.serial));
        let err = self.path().join(format!("stderr-{}", self.serial));
        self.child = Some(
            Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(File::create(&out)?)
                .stderr(File::create(&err)?)
                .spawn()?,
        );
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self
                .child
                .as_mut()
                .expect("BUG: child installed")
                .try_wait()?
            {
                break status;
            }
            if self.cancel.load(Ordering::Acquire) == CANCELLED || started.elapsed() >= timeout {
                self.stop()?;
                return Err(invalid(format!(
                    "{program} cancelled or exceeded tool deadline"
                )));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        self.child = None;
        if !status.success() {
            return Err(BuildError::CommandFailed {
                command: program.into(),
                exit_code: status.code().unwrap_or(-1),
                stderr: String::from_utf8_lossy(&fs::read(err)?).into_owned(),
            });
        }
        self.check_cancel()?;
        Ok(fs::read(out)?)
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        if self.child.is_some() && self.stop().is_err() {
            let path = self.preserve();
            // Cleanup uncertainty must never delete files a surviving child can
            // still access, including when the worker itself unwinds.
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0287: Work::drop reports unconfirmed cleanup without unwinding further"
            )]
            if let Err(payload) = std::panic::catch_unwind(|| {
                let _ = crate::ui::error(format!(
                    "child termination unconfirmed; retained the iOS packaging scratch at {}",
                    path.display()
                ));
            }) {
                // Destroyed under containment, as `flui_foundation::panic::
                // discard_payload` does (ADR-0281).
                let mut pending = Some(payload);
                while let Some(payload) = pending.take() {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0287: a payload's drop runs contained inside Work::drop"
                    )]
                    if let Err(next) =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload)))
                    {
                        pending = Some(next);
                    }
                }
            }
        }
    }
}
fn no_symlink_destination(path: &Path) -> BuildResult<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(invalid("output XCFramework must not be a symlink"))
        }
        Ok(meta) if !meta.is_dir() => {
            Err(invalid("existing XCFramework output must be a directory"))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
fn build(groups: Vec<Group>, output: &Path, cancel: Arc<AtomicU8>) -> BuildResult<FinalArtifacts> {
    let destination = output.join("flui.xcframework");
    no_symlink_destination(&destination)?;
    fs::create_dir_all(output)?;
    let parent = output.canonicalize()?;
    let final_path = parent.join("flui.xcframework");
    let mut work = Work::new(&parent, cancel)?;
    let mut libraries = BTreeMap::new();
    for group in &groups {
        for (arch, input) in &group.inputs {
            let bytes = work.command(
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
            work.command("xcrun", &args)?;
        }
        libraries.insert(group.variant, library);
    }
    let staged = work.path().join("flui.xcframework");
    let mut args: Vec<OsString> = vec!["-create-xcframework".into()];
    for path in libraries.values() {
        args.extend(["-library".into(), path.as_os_str().into()]);
    }
    args.extend(["-output".into(), staged.as_os_str().into()]);
    work.command("xcodebuild", &args)?;
    let plist = work.command(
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
    let size_bytes = size(&staged)?;
    commit(&mut work, &staged, &final_path)?;
    Ok(FinalArtifacts {
        app_binary: destination,
        size_bytes,
    })
}
fn commit(work: &mut Work, staged: &Path, final_path: &Path) -> BuildResult<()> {
    work.check_cancel()?;
    no_symlink_destination(final_path)?;
    work.cancel
        .compare_exchange(RUNNING, COMMITTING, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| invalid("packaging cancelled before publication"))?;
    // No await/cancellation point after commit wins.
    publish(work, staged, final_path, |from, to| fs::rename(from, to))
}
fn publish(
    work: &mut Work,
    staged: &Path,
    destination: &Path,
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> BuildResult<()> {
    let backup = work.path().join("previous-output");
    let existed = destination.exists();
    if existed {
        rename(destination, &backup)?;
    }
    if let Err(error) = rename(staged, destination) {
        if existed && let Err(rollback) = rename(&backup, destination) {
            let retained = work.preserve();
            return Err(invalid(format!(
                "publication failed: {error}; rollback failed: {rollback}; previous output retained at {}",
                retained.join("previous-output").display()
            )));
        }
        return Err(error.into());
    }
    Ok(())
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
fn size(path: &Path) -> BuildResult<u64> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(invalid("XCFramework output contains a symlink"));
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    fs::read_dir(path)?.try_fold(0u64, |total, entry| Ok(total + size(&entry?.path())?))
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
    let cancel = Arc::new(AtomicU8::new(RUNNING));
    let _guard = CancelOnDrop(Arc::clone(&cancel));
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
            Build::at(&app_dir).selecting(Selection::of_built(built.as_ref())),
            &[triple.as_str()],
        )?;
        crate::build::apple_opening::warn_about_types_only_a_linked_crate_declares(&declarations);
        let filename = format!("{}.app", bundle.name);
        let destination = output.join(&filename);
        no_symlink_destination(&destination)?;
        fs::create_dir_all(&output)?;
        let parent = output.canonicalize()?;
        let mut work = Work::new(&parent, cancel)?;
        let architectures = work.command(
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
        let header = work.command(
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
        let plist = application_info_plist(&bundle, &numbers, &minimum, platform, &declarations);
        let info = staged.join("Info.plist");
        fs::write(
            &info,
            serde_json::to_vec(&plist).map_err(|error| invalid(error.to_string()))?,
        )?;
        work.command(
            "plutil",
            &["-convert".into(), "xml1".into(), info.into_os_string()],
        )?;
        let declared = if app_privacy.is_file() {
            let json = work.command(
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
        work.command(
            "plutil",
            &["-convert".into(), "xml1".into(), privacy.into_os_string()],
        )?;
        // The bundle's root is its resources on iOS (ADR-0384 §3).
        crate::build::assets::stage(&assets, &staged)?;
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
            &mut |program, args| work.command(program, args),
        )?;
        let size_bytes = size(&staged)?;
        commit(&mut work, &staged, &parent.join(filename))?;
        Ok(FinalArtifacts {
            app_binary: destination,
            size_bytes,
        })
    })
    .await
    .map_err(|error| invalid(format!("application packaging worker failed: {error}")))?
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
        "UISupportedInterfaceOrientations":["UIInterfaceOrientationPortrait","UIInterfaceOrientationLandscapeLeft","UIInterfaceOrientationLandscapeRight"],
        // iPad multitasking (Split View, Slide Over, Stage Manager) requires
        // all four orientations unless the application sets
        // `UIRequiresFullScreen`; the key `~ipad` overrides the phone list on
        // an iPad, so the phone list keeps `PortraitUpsideDown` out. Neither
        // `flui.toml` nor the platform sources set `UIRequiresFullScreen`
        // yet, so the iPad list is always the four.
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
    fn token() -> Arc<AtomicU8> {
        Arc::new(AtomicU8::new(RUNNING))
    }
    fn publication_rolls_back_and_retains_backup_when_rollback_fails() {
        for rollback_fails in [false, true] {
            let dir = tempfile::tempdir().expect("temp");
            let output = dir.path().join("flui.xcframework");
            fs::create_dir(&output).expect("old");
            fs::write(output.join("sentinel"), "old").expect("sentinel");
            let mut work = Work::new(dir.path(), token()).expect("work");
            let scratch = work.path().to_path_buf();
            let staged = scratch.join("new");
            fs::create_dir(&staged).expect("new");
            let mut calls = 0;
            let error = publish(&mut work, &staged, &output, |from, to| {
                calls += 1;
                if calls == 2 || (calls == 3 && rollback_fails) {
                    Err(std::io::Error::other("injected rename failure"))
                } else {
                    fs::rename(from, to)
                }
            })
            .expect_err("publication failure");
            drop(work);
            if rollback_fails {
                assert!(error.to_string().contains(scratch.to_str().expect("path")));
                assert_eq!(
                    fs::read(scratch.join("previous-output/sentinel")).expect("retained backup"),
                    b"old"
                );
                fs::remove_dir_all(scratch).expect("test cleanup");
            } else {
                assert_eq!(
                    fs::read(output.join("sentinel")).expect("restored old"),
                    b"old"
                );
                assert!(!scratch.exists());
            }
        }
    }
    fn cancelled_before_commit_preserves_destination() {
        let dir = tempfile::tempdir().expect("temp");
        let output = dir.path().join("flui.xcframework");
        fs::create_dir(&output).expect("output");
        fs::write(output.join("sentinel"), "old").expect("sentinel");
        let state = token();
        let mut work = Work::new(dir.path(), Arc::clone(&state)).expect("work");
        let staged = work.path().join("new");
        fs::create_dir(&staged).expect("new");
        drop(CancelOnDrop(state));
        assert!(commit(&mut work, &staged, &output).is_err());
        assert_eq!(
            fs::read(output.join("sentinel")).expect("old output"),
            b"old"
        );
        let state = token();
        state.store(COMMITTING, Ordering::Release);
        drop(CancelOnDrop(Arc::clone(&state)));
        assert_eq!(state.load(Ordering::Acquire), COMMITTING);
    }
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
            (
                "publication rolls back and retains backup when rollback fails",
                publication_rolls_back_and_retains_backup_when_rollback_fails,
            ),
            (
                "cancelled before commit preserves destination",
                cancelled_before_commit_preserves_destination,
            ),
        ]);
    }
}
