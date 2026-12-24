mod training;

use crate::BuildTarget;
use crate::build::android::PackageFormats;
use crate::build::app_icon::AppIcon;
use crate::build::apple_signing::{self, BundlePlan, BundlePlatform, Notary, Signature};
use crate::build::error::BuildError;
use crate::build::linux_package::{self, Format};
use crate::build::msix::{self, DeclaredPackage, Logo, LogoSource, ToolSearch};
use crate::build::platform::{BuildUnit as CargoBuildUnit, BuilderContext};
use crate::build::util::cargo;
use crate::build::{
    AndroidBuilder, AppBundle, BuilderContextBuilder, DesktopBuilder, IosBuilder, Platform,
    Profile, WebBuilder,
};
use crate::error::{CliError, CliResult, ResultExt};
use crate::ui;
use console::style;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Which binary of the project a command reads: `flui build`'s `--example`
/// and `--package`, which `flui doctor --domains` takes too, so both read
/// the same member.
#[derive(Debug, Clone, PartialEq, Eq, Default, clap::Args)]
pub(crate) struct UnitSelection {
    /// A named example instead of the current package's binary.
    ///
    /// Needed inside the FLUI source tree, where the runnable entry points
    /// are examples (`counter`, ...) rather than one application package.
    #[arg(long, conflicts_with = "package")]
    pub(crate) example: Option<String>,

    /// A named workspace package's binary.
    #[arg(long)]
    pub(crate) package: Option<String>,
}

impl UnitSelection {
    /// The cargo unit selected: the example, the package's binary, or the
    /// current directory's own binary when neither is named.
    #[must_use]
    pub(crate) fn binary(&self) -> CargoBuildUnit {
        match (&self.example, &self.package) {
            (Some(example), _) => CargoBuildUnit::Example(example.clone()),
            (None, Some(package)) => CargoBuildUnit::Package(package.clone()),
            (None, None) => CargoBuildUnit::DefaultBinary,
        }
    }

    /// Whether `--example` or `--package` is given.
    #[must_use]
    pub(crate) fn is_named(&self) -> bool {
        self.example.is_some() || self.package.is_some()
    }
}

/// Build options collected into a struct to avoid excessive bool parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct BuildOptions {
    /// Build in release mode.
    pub(crate) release: bool,
    /// Desktops: optimize by a profile of the tests.
    pub(crate) pgo: bool,
    /// iOS: Build device and simulator libraries (XCFramework without an Xcode project).
    pub(crate) universal: bool,
    /// Select iOS static-library/XCFramework delivery instead of an application.
    pub(crate) library: bool,
    /// Exact iOS simulator UDID (resolved before compilation).
    pub(crate) simulator: Option<String>,
    /// The example or workspace package built, or the current package's
    /// binary.
    pub(crate) unit: UnitSelection,
    /// iOS and macOS: resolve how the bundle is signed and print it: its
    /// entitlements, the commands for the bundle as staged, and where the
    /// nested code they sign first is looked for; compile, stage and sign
    /// nothing.
    pub(crate) dry_run: bool,
    /// macOS: have Apple notarise the signed bundle.
    pub(crate) notarize: bool,
    /// Windows: package the application as MSIX.
    pub(crate) msix: bool,
    /// iOS: also make the `.ipa` App Store Connect takes.
    pub(crate) ipa: bool,
    /// Linux: also make an AppImage.
    pub(crate) appimage: bool,
    /// Linux: also make a Flatpak bundle.
    pub(crate) flatpak: bool,
    /// Android: also make the app bundle Google Play takes.
    pub(crate) aab: bool,
    /// Android: the ABIs built, each once, or 64-bit ARM when empty.
    pub(crate) abis: Vec<String>,
}

impl BuildOptions {
    /// Resolve the cargo unit this build selects.
    ///
    /// `--example` and `--package` are mutually exclusive (clap's
    /// `conflicts_with` on [`UnitSelection`]); neither given is the
    /// generated-project default: the current directory's own binary.
    fn cargo_target(&self) -> CargoBuildUnit {
        if self.library {
            return CargoBuildUnit::Library {
                package: self.unit.package.clone(),
            };
        }
        self.unit.binary()
    }

    /// The ABIs an Android build compiles, in the order given, each once:
    /// 64-bit ARM when none is named.
    fn android_abis(&self) -> Vec<String> {
        if self.abis.is_empty() {
            return vec!["arm64-v8a".to_owned()];
        }
        let mut abis = Vec::new();
        for abi in &self.abis {
            if !abis.contains(abi) {
                abis.push(abi.clone());
            }
        }
        abis
    }

    /// The cargo unit's kind and name, for the `build.start` JSON event.
    fn unit_descriptor(&self) -> (&'static str, Option<String>) {
        if self.library {
            return ("lib", self.unit.package.clone());
        }
        match (&self.unit.example, &self.unit.package) {
            (Some(example), _) => ("example", Some(example.clone())),
            (None, Some(package)) => ("package", Some(package.clone())),
            (None, None) => ("bin", None),
        }
    }
}

/// How a package artifact is signed: its `signing` in the `--json` result,
/// one value per state (`debug-key`, `application-key` for an APK or an app bundle; `signed`,
/// `ad-hoc`, `unsigned` for an Apple bundle; `signed`, `unsigned`,
/// `test-package` for an MSIX package).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
enum ArtifactSigning {
    Android(crate::build::android_signing::PackageSigning),
    Apple(Signature),
    Msix(msix::Signing),
}

impl std::fmt::Display for ArtifactSigning {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Android(signing) => signing.fmt(formatter),
            Self::Apple(signing) => signing.fmt(formatter),
            Self::Msix(signing) => signing.fmt(formatter),
        }
    }
}

/// One artifact a build produced: reported in human output (path + size) and
/// in the `build.done` JSON event.
struct Artifact {
    /// `"binary"` | `"app-bundle"` | `"ipa"` | `"apk"` | `"aab"` | `"msix"` | `"xcframework"` | `"wasm"` |
    /// `"dir"`.
    ///
    /// This is the stable, machine-facing tag: it never changes shape based
    /// on how the build was invoked. See `label` for the human-facing text.
    kind: &'static str,
    /// Override for the human success line when `kind` alone would be
    /// misleading — e.g. `macos --universal` reports the same `"binary"`
    /// kind as a plain non-macOS desktop build, but here it means "fused,
    /// not bundled", which is worth spelling out. `None` shows `kind` as-is.
    label: Option<&'static str>,
    /// Where the artifact was delivered.
    path: PathBuf,
    /// Size on disk (the sum of contained files for a bundle/directory).
    size_bytes: u64,
    /// How a package is signed (the APK's key, whether the Apple bundle is
    /// signed, signed ad hoc or unsigned, or whether the MSIX package is
    /// signed, unsigned or a test package), which a CI job reads from
    /// `--json` before it ships a release.
    signing: Option<ArtifactSigning>,
}

impl Artifact {
    fn new(kind: &'static str, path: PathBuf, size_bytes: u64) -> Self {
        Self {
            kind,
            label: None,
            path,
            size_bytes,
            signing: None,
        }
    }

    /// The artifact, signed as `signing` says.
    fn signed(mut self, signing: ArtifactSigning) -> Self {
        self.signing = Some(signing);
        self
    }

    /// Override the human-facing success line's description without
    /// changing the machine-facing JSON `kind`.
    fn with_label(mut self, label: &'static str) -> Self {
        self.label = Some(label);
        self
    }

    /// What the human success line calls this artifact.
    fn display_kind(&self) -> &'static str {
        self.label.unwrap_or(self.kind)
    }

    fn to_json(&self) -> serde_json::Value {
        let mut json = serde_json::json!({
            "kind": self.kind,
            "path": self.path.display().to_string(),
            "size_bytes": self.size_bytes,
        });
        if let Some(signing) = self.signing {
            json["signing"] = serde_json::json!(signing);
        }
        json
    }
}

/// Drive one of the async builders to completion on the build runtime
/// `execute` entered; a plain executor cannot, because the builders spawn
/// `tokio::process` children that need the runtime's reactor.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Handle::current().block_on(future)
}

/// Render a byte count the way a person reads it: KB below one MB, MB above.
fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let bytes = bytes as f64;
    if bytes >= MB {
        format!("{:.2} MB", bytes / MB)
    } else {
        format!("{:.2} KB", bytes / KB)
    }
}

/// Refuse to do any build work outside a FLUI/Cargo project.
///
/// Every build backend eventually shells out to `cargo`, so the one thing
/// they all need is a `Cargo.toml` at the workspace root. Checking it up
/// front turns "some tool 40 seconds in reported a confusing cargo error"
/// into an immediate, exact diagnosis.
///
/// A project with a `flui.toml` also gets its `.cargo/config.toml` brought in
/// line with the application identifier and the languages there, before
/// anything compiles.
fn ensure_flui_project(root: &Path) -> CliResult<Option<crate::config::FluiConfig>> {
    let config = read_flui_project(root)?;
    if let Some(config) = &config {
        crate::config::sync_app_env(root, config)?;
    }
    Ok(config)
}

/// The project in `root`: its `flui.toml`, read and checked, `None` without
/// one; refused when `root` holds no `Cargo.toml`. Writes nothing, so a dry
/// run reads the project through it.
fn read_flui_project(root: &Path) -> CliResult<Option<crate::config::FluiConfig>> {
    if !root.join("Cargo.toml").is_file() {
        return Err(CliError::NotFluiProject {
            reason: "Cargo.toml not found".into(),
        });
    }
    let manifest = root.join("flui.toml");
    if manifest.is_file() {
        Ok(Some(crate::config::FluiConfig::load_from(&manifest)?))
    } else {
        Ok(None)
    }
}

/// The project in `root` as `options` builds it: read alone in a dry run,
/// its cargo configuration brought in line otherwise.
fn project_of(root: &Path, options: &BuildOptions) -> CliResult<Option<crate::config::FluiConfig>> {
    if options.dry_run {
        read_flui_project(root)
    } else {
        ensure_flui_project(root)
    }
}

/// Execute the build command with the selectors and switches `options`
/// collects from the command line.
///
/// # Errors
///
/// Returns an error if the build fails for the target platform.
pub(crate) fn execute(
    target: BuildTarget,
    options: BuildOptions,
    output: Option<PathBuf>,
) -> CliResult<()> {
    validate_options(target, &options)?;
    run(target, options, output)
}

/// Reject conflicting selectors before any environment probing or build
/// work starts. Each message names the exact flags in conflict.
///
/// `--lib`/`--example`, `--example`/`--package` and `--universal`/`--simulator`
/// are *not* checked here: clap's own `conflicts_with` on those arguments (`main.rs`, [`UnitSelection`])
/// already rejects them, before this function ever runs. Duplicating that
/// check here would be dead code.
fn validate_options(target: BuildTarget, options: &BuildOptions) -> CliResult<()> {
    if target == BuildTarget::Android && options.unit.is_named() {
        return Err(CliError::Usage(
            "Android APK builds select the current package's library; --example and --package are unsupported".into(),
        ));
    }
    let is_desktop = matches!(
        target,
        BuildTarget::Desktop | BuildTarget::Windows | BuildTarget::Linux | BuildTarget::Macos
    );
    if options.pgo && !is_desktop {
        return Err(CliError::Usage(format!(
            "--pgo learns from the application's tests, which run on this machine: pass it with \
             `flui build desktop --release --pgo`, not with `flui build {target}`"
        )));
    }
    if options.library && target != BuildTarget::Ios {
        return Err(CliError::Usage(
            "--lib is an iOS-only option; pass it with `flui build ios --lib`".into(),
        ));
    }
    if options.simulator.is_some() && target != BuildTarget::Ios {
        return Err(CliError::Usage(
            "--simulator is an iOS-only option; pass it with `flui build ios --simulator <UDID>`"
                .into(),
        ));
    }
    if options.ipa {
        if target != BuildTarget::Ios {
            return Err(CliError::Usage(
                "--ipa is an iOS-only option; pass it with `flui build ios --ipa`".into(),
            ));
        }
        if options.library || options.simulator.is_some() {
            return Err(CliError::Usage(
                "--ipa archives an application built for a device; --lib builds none and \
                 --simulator builds for the Simulator"
                    .into(),
            ));
        }
    }
    if options.dry_run && !matches!(target, BuildTarget::Ios | BuildTarget::Macos) {
        return Err(CliError::Usage(format!(
            "--dry-run shows how an iOS or macOS bundle is signed, and only `flui build ios` and \
             `flui build macos` take it: pass it with `flui build ios --dry-run` or `flui build \
             macos --dry-run`, not with `flui build {target}`"
        )));
    }
    if options.notarize {
        if target != BuildTarget::Macos {
            return Err(CliError::Usage(
                "--notarize is a macOS-only option; pass it with `flui build macos --notarize`"
                    .into(),
            ));
        }
        if options.universal || options.dry_run {
            return Err(CliError::Usage(
                "--notarize sends a signed .app to Apple; --universal delivers a bare executable \
                 and --dry-run builds none"
                    .into(),
            ));
        }
    }
    if target != BuildTarget::Linux {
        for (given, flag) in [
            (options.appimage, "--appimage"),
            (options.flatpak, "--flatpak"),
        ] {
            if given {
                return Err(CliError::Usage(format!(
                    "{flag} is a Linux-only option; pass it with `flui build linux {flag}`"
                )));
            }
        }
    }
    if options.msix && target != BuildTarget::Windows {
        return Err(CliError::Usage(
            "--msix is a Windows-only option; pass it with `flui build windows --msix`".into(),
        ));
    }
    if target != BuildTarget::Android {
        for (given, flag) in [(options.aab, "--aab"), (!options.abis.is_empty(), "--abi")] {
            if given {
                return Err(CliError::Usage(format!(
                    "{flag} is an Android-only option; pass it with `flui build android {flag}`"
                )));
            }
        }
    }
    if options.aab {
        // https://developer.android.com/google/play/requirements/64-bit
        for (narrow, wide) in [("armeabi-v7a", "arm64-v8a"), ("x86", "x86_64")] {
            let built = |abi: &str| options.android_abis().iter().any(|built| built == abi);
            if built(narrow) && !built(wide) {
                return Err(CliError::Usage(format!(
                    "Google Play takes no app bundle with {narrow} libraries and no {wide} ones; \
                     add `--abi {wide}`"
                )));
            }
        }
    }
    if options.dry_run && (options.library || options.universal) {
        return Err(CliError::Usage(
            "--dry-run shows how an application bundle is signed; --lib and --universal build \
             none"
                .into(),
        ));
    }
    if options.universal && !options.library && target == BuildTarget::Ios {
        return Err(CliError::Usage(
            "--universal requires --lib on iOS: an application delivery cannot be built as a universal XCFramework"
                .into(),
        ));
    }
    Ok(())
}

/// Dispatch to the platform backend, time it, and report the outcome
/// uniformly (human text plus `build.start`/`build.done` JSON events).
fn run(target: BuildTarget, options: BuildOptions, output: Option<PathBuf>) -> CliResult<()> {
    let mode = if options.release { "release" } else { "debug" };
    let (unit_kind, unit_name) = options.unit_descriptor();

    ui::intro(style(format!(" flui build {target} ")).on_cyan().black())?;
    ui::info(format!("Mode: {}", style(mode).cyan()))?;
    ui::emit(
        "build.start",
        &serde_json::json!({
            "platform": target.to_string(),
            "profile": mode,
            "unit": { "kind": unit_kind, "name": unit_name },
        }),
    );

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to start the build runtime")?;
    let _reactor = runtime.enter();

    let started = Instant::now();
    let result = match target {
        BuildTarget::Android => build_android(&options, output.as_ref()),
        BuildTarget::Ios => build_ios(&options, output.as_ref()),
        BuildTarget::Web => build_web(&options, output.as_ref()),
        BuildTarget::Desktop => build_desktop(&options, output.as_ref()),
        BuildTarget::Windows | BuildTarget::Linux | BuildTarget::Macos => {
            build_specific_platform(target, &options, output.as_ref())
        }
    };
    let seconds = started.elapsed().as_secs_f64();

    match result {
        Ok(_) if options.dry_run => {
            ui::emit(
                "build.done",
                &serde_json::json!({
                    "ok": true,
                    "platform": target.to_string(),
                    "dry_run": true,
                    "artifacts": [],
                    "seconds": seconds,
                }),
            );
            ui::outro("Dry run: nothing was compiled, staged or signed")?;
            Ok(())
        }
        Ok(artifacts) => {
            ui::emit(
                "build.done",
                &serde_json::json!({
                    "ok": true,
                    "platform": target.to_string(),
                    "artifacts": artifacts.iter().map(Artifact::to_json).collect::<Vec<_>>(),
                    "seconds": seconds,
                }),
            );
            for artifact in &artifacts {
                let signing = artifact
                    .signing
                    .map_or_default(|signing| format!(", {signing}"));
                ui::success(format!(
                    "{}: {} ({}{signing})",
                    artifact.display_kind(),
                    artifact.path.display(),
                    human_size(artifact.size_bytes)
                ))?;
            }
            ui::outro(format!("{} Built in {:.1}s", style("✓").green(), seconds))?;
            Ok(())
        }
        Err(error) => {
            ui::emit(
                "build.done",
                &serde_json::json!({
                    "ok": false,
                    "platform": target.to_string(),
                    "artifacts": [],
                    "seconds": seconds,
                }),
            );
            ui::outro_cancel(format!("Build failed: {error}"))?;
            Err(error)
        }
    }
}

/// Resolve application-bundle metadata for a macOS build, from `flui.toml`.
///
/// A `.app` needs a display name and a bundle identifier; `flui.toml`'s
/// `[app].name`/`[app].id` are exactly those. When the file is absent
/// (e.g. building an in-repo example), the directory name stands in — a bundle
/// still gets staged, with a derived identifier, rather than the build silently
/// degrading to a bare binary.
fn macos_bundle() -> CliResult<AppBundle> {
    let root = std::env::current_dir().context("failed to resolve application directory")?;
    bundle_at(&root, crate::app_id::AppId::apple_bundle_id)
}

/// The application at `root` for a Linux build, resolved as `macos_bundle` does
/// it: the name its desktop entry shows and, when `flui.toml` declares it,
/// the identifier the entry and its MIME types are installed under (without
/// one, the executable names them: `linux_desktop`).
fn linux_bundle(root: &std::path::Path) -> CliResult<AppBundle> {
    let mut bundle = bundle_at(root, crate::app_id::AppId::desktop_entry_id)?;
    if let Some(crate::config::Project { config, dir }) = crate::config::project_at(root)? {
        if let Some(icon) = &config.app.icon {
            bundle.icon = Some(AppIcon::read(&dir, icon)?);
        }
        bundle.categories = config.linux.categories;
    }
    Ok(bundle)
}

/// The application at `root`, named by `flui.toml` (or its directory), with
/// `identifier` deriving the platform's identifier from its id.
fn bundle_at(
    root: &std::path::Path,
    identifier: fn(&crate::app_id::AppId) -> String,
) -> CliResult<AppBundle> {
    let manifest = root.join("flui.toml");
    match std::fs::symlink_metadata(&manifest) {
        Ok(_) => {
            let config = crate::config::FluiConfig::load_from(&manifest)?;
            Ok(AppBundle::of_app(&config.app, identifier(&config.app.id)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let name = root
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| {
                    crate::error::CliError::Missing(
                        "Application directory has no usable bundle name".into(),
                    )
                })?;
            Ok(AppBundle::new(
                name,
                identifier(&crate::app_id::AppId::unconfigured(name)),
            ))
        }
        Err(error) => Err(crate::error::CliError::context(
            error,
            format!("failed to inspect {}", manifest.display()),
        )),
    }
}

fn build_android(options: &BuildOptions, output: Option<&PathBuf>) -> CliResult<Vec<Artifact>> {
    let workspace_root = std::env::current_dir()?;
    ensure_flui_project(&workspace_root)?;

    let spinner = ui::spinner();
    spinner.start("Building Android package...");

    let profile = if options.release {
        Profile::Release
    } else {
        Profile::Debug
    };

    let abis = options.android_abis();
    let packages = if options.aab {
        PackageFormats::ApkAndBundle
    } else {
        PackageFormats::Apk
    };

    // Before SDK discovery: a refused `flui.toml` needs no SDK to report.
    let floors = crate::config::project_floors(&workspace_root)?;
    let android_builder =
        AndroidBuilder::new(&workspace_root).context("failed to initialize Android builder")?;

    let mut builder = BuilderContextBuilder::new(workspace_root)
        .floors(floors)
        .platform(Platform::Android {
            targets: abis.clone(),
        })
        .profile(profile);

    if let Some(out) = output {
        builder = builder.output_dir(out.clone());
    }

    let ctx = builder.build();

    std::fs::create_dir_all(&ctx.output_dir)?;

    ui::emit("build.phase", &serde_json::json!({ "name": "validate" }));
    spinner.start("Validating Android environment...");
    android_builder
        .validate_environment(&abis, profile, packages)
        .context("Android environment validation failed")?;

    ui::emit("build.phase", &serde_json::json!({ "name": "build_rust" }));
    spinner.start("Building Rust libraries...");
    let artifacts =
        block_on(android_builder.build_rust(&ctx)).context("failed to build Rust libraries")?;

    ui::emit(
        "build.phase",
        &serde_json::json!({ "name": "build_platform" }),
    );
    spinner.start("Packaging...");
    let package = block_on(android_builder.build_platform(&ctx, &artifacts, packages))
        .context("failed to package the application")?;

    spinner.stop(format!("{} Android package built", style("✓").green()));

    let signing = ArtifactSigning::Android(package.signing);
    Ok(std::iter::once(("apk", package.apk))
        .chain(package.bundle.map(|bundle| ("aab", bundle)))
        .map(|(kind, built)| {
            Artifact::new(kind, built.app_binary, built.size_bytes).signed(signing)
        })
        .collect())
}

fn build_ios(options: &BuildOptions, output: Option<&PathBuf>) -> CliResult<Vec<Artifact>> {
    let workspace_root = std::env::current_dir()?;
    let config = project_of(&workspace_root, options)?;

    let profile = if options.release {
        Profile::Release
    } else {
        Profile::Debug
    };

    let simulator = options
        .simulator
        .as_deref()
        .map(super::ios::resolve_simulator)
        .transpose()?;
    let targets = if let Some(simulator) = &simulator {
        vec![simulator.triple.clone()]
    } else if options.universal {
        vec![
            "aarch64-apple-ios".to_string(),
            "aarch64-apple-ios-sim".to_string(),
        ]
    } else {
        vec!["aarch64-apple-ios".to_string()]
    };
    let application_triple = targets.first().cloned();

    let ios_builder = IosBuilder::new();

    let bundle = super::ios::configured_bundle(&workspace_root)?;
    let floors = crate::config::project_floors(&workspace_root)?;
    let mut builder = BuilderContextBuilder::new(workspace_root)
        .floors(floors)
        .platform(Platform::Ios { targets })
        .target(options.cargo_target())
        .profile(profile);
    if !options.library
        && let Some(bundle) = bundle
    {
        builder = builder.bundle(bundle);
    }
    if let Some(out) = output {
        builder = builder.output_dir(out.clone());
    }
    let mut ctx = builder.build();

    // Every refusal the project or the host decides of the bundle's
    // signature is made here, before the application compiles.
    let signing = match (&application_triple, options.library) {
        (Some(triple), false) => {
            let planned = apple_plan(
                &ctx,
                BundlePlatform::of_ios_triple(triple),
                triple,
                config.as_ref(),
                options,
            )?;
            if options.dry_run {
                show_plan(&planned, &ctx.output_dir)?;
                return Ok(Vec::new());
            }
            if options.ipa
                && let Some(remark) = planned.store_remark()
            {
                ui::remark(remark)?;
            }
            let signing = planned.plan.signing();
            ctx.apple_signing = Some(planned.plan);
            Some(signing)
        }
        _ => None,
    };

    let spinner = ui::spinner();
    ui::emit("build.phase", &serde_json::json!({ "name": "validate" }));
    spinner.start("Validating iOS environment...");
    IosBuilder::validate_environment(&ctx.workspace_root)
        .context("iOS environment validation failed")?;

    ui::emit("build.phase", &serde_json::json!({ "name": "build_rust" }));
    spinner.start("Building iOS Rust target...");
    let artifacts =
        block_on(ios_builder.build_rust(&ctx)).context("failed to build iOS Rust target")?;

    ui::emit(
        "build.phase",
        &serde_json::json!({ "name": "build_platform" }),
    );
    spinner.start("Building iOS app...");
    let final_artifacts = block_on(ios_builder.build_platform(&ctx, &artifacts))
        .context("failed to build iOS app")?;

    if let Some(simulator) = simulator {
        super::ios::check_runtime(&simulator, &final_artifacts.app_binary)?;
    }
    spinner.stop(format!("{} iOS build finished", style("✓").green()));

    if options.library {
        return Ok(vec![Artifact::new(
            "xcframework",
            final_artifacts.app_binary,
            final_artifacts.size_bytes,
        )]);
    }
    let app = final_artifacts.app_binary;
    let archive = options
        .ipa
        .then(|| -> CliResult<Artifact> {
            let archive = app.with_extension("ipa");
            let size_bytes =
                crate::build::ipa::write(&app, &archive).context("failed to archive the bundle")?;
            Ok(Artifact::new("ipa", archive, size_bytes))
        })
        .transpose()?;
    Ok(
        std::iter::once(Artifact::new("app-bundle", app, final_artifacts.size_bytes))
            .chain(archive)
            .map(|artifact| match signing {
                Some(signing) => artifact.signed(ArtifactSigning::Apple(signing)),
                None => artifact,
            })
            .collect(),
    )
}

/// How the bundle `ctx` builds for `triple` on `platform` is signed, as the
/// project's `[signing.apple]` in `config` asks: every refusal the project or
/// the host decides of it, made before anything compiles. A build says what
/// there is to say of the signature ([`BundlePlan::remark`]); a dry run
/// shows it in the plan instead.
fn apple_plan(
    ctx: &BuilderContext,
    platform: BundlePlatform,
    triple: &str,
    config: Option<&crate::config::FluiConfig>,
    options: &BuildOptions,
) -> CliResult<BundlePlan> {
    let settings = config.and_then(|config| config.signing.apple.as_ref());
    let mode = if options.dry_run {
        apple_signing::Mode::DryRun
    } else {
        apple_signing::Mode::Build
    };
    let planned = block_on(BundlePlan::resolve(ctx, platform, triple, settings, mode))?;
    if !options.dry_run
        && let Some(remark) = planned.remark()
    {
        ui::remark(remark)?;
    }
    Ok(planned)
}

/// What a macOS build that stages no bundle says when `[signing.apple]`
/// names an identity: the executable it delivers is not signed. `universal`
/// is `--universal`, which fuses an executable on any host; otherwise the
/// host is not a Mac, which alone stages the bundle `[signing.apple]` signs.
fn unbundled_signing_remark(
    config: Option<&crate::config::FluiConfig>,
    universal: bool,
) -> Option<&'static str> {
    config
        .and_then(|config| config.signing.apple.as_ref())
        .and_then(|apple| apple.identity.as_ref())?;
    Some(if universal {
        "flui.toml's [signing.apple] signs an .app bundle, and --universal delivers a bare \
         executable: it is not signed"
    } else {
        "flui.toml's [signing.apple] signs the .app bundle only a Mac stages: this host copies \
         the bare executable, which is not signed"
    })
}

/// The artifact of a `flui build macos` that delivered `path` (`size_bytes`):
/// the `.app` a Mac staged, signed as `staged` says, or else the bare
/// executable another host copies or `--universal` fuses (`universal`),
/// which `--json` reports `unsigned` when `config` asks for signing
/// ([`unbundled_signing_remark`]).
fn macos_artifact(
    path: PathBuf,
    size_bytes: u64,
    staged: Option<Signature>,
    config: Option<&crate::config::FluiConfig>,
    universal: bool,
) -> Artifact {
    if let Some(signing) = staged {
        return Artifact::new("app-bundle", path, size_bytes)
            .signed(ArtifactSigning::Apple(signing));
    }
    let artifact = Artifact::new("binary", path, size_bytes);
    let artifact = if universal {
        artifact.with_label("universal binary (not bundled)")
    } else {
        artifact
    };
    match unbundled_signing_remark(config, universal) {
        Some(_) => artifact.signed(ArtifactSigning::Apple(Signature::Unsigned)),
        None => artifact,
    }
}

/// What `--dry-run` prints of `planned`, the bundle in `output_dir`: the
/// `build.plan` event in `--json`, its lines on stdout otherwise.
fn show_plan(planned: &BundlePlan, output_dir: &Path) -> CliResult<()> {
    use std::io::Write as _;

    let description = planned.describe(output_dir);
    ui::emit("build.plan", &description);
    if !ui::is_json() {
        std::io::stdout()
            .write_all(description.to_text().as_bytes())
            .context("failed to print the signing plan")?;
    }
    Ok(())
}

fn build_web(options: &BuildOptions, output: Option<&PathBuf>) -> CliResult<Vec<Artifact>> {
    let workspace_root = std::env::current_dir()?;
    ensure_flui_project(&workspace_root)?;

    let spinner = ui::spinner();
    spinner.start("Building Web (WASM)...");

    let profile = if options.release {
        Profile::Release
    } else {
        Profile::Debug
    };

    let web_builder = WebBuilder::new(&workspace_root);

    let project = crate::config::nearest_project(&workspace_root)?;
    let floors = crate::config::floors_of(project.as_ref().map(|project| &project.config))?;
    let page = crate::config::web_page(project.as_ref());
    let mut builder = BuilderContextBuilder::new(workspace_root)
        .floors(floors)
        .platform(Platform::Web { page })
        .target(options.cargo_target())
        .profile(profile);

    if let Some(out) = output {
        builder = builder.output_dir(out.clone());
    }

    let ctx = builder.build();

    std::fs::create_dir_all(&ctx.output_dir)?;

    ui::emit("build.phase", &serde_json::json!({ "name": "validate" }));
    spinner.start("Validating Web environment...");
    web_builder
        .validate_environment()
        .context("Web environment validation failed")?;

    ui::emit("build.phase", &serde_json::json!({ "name": "build_rust" }));
    spinner.start("Building WASM...");
    let artifacts = block_on(web_builder.build_rust(&ctx)).context("failed to build WASM")?;

    ui::emit(
        "build.phase",
        &serde_json::json!({ "name": "build_platform" }),
    );
    spinner.start("Building web package...");
    let final_artifacts = block_on(web_builder.build_platform(&ctx, &artifacts))
        .context("failed to build web package")?;

    spinner.stop(format!("{} Web package built", style("✓").green()));

    Ok(vec![Artifact::new(
        "dir",
        ctx.output_dir,
        final_artifacts.size_bytes,
    )])
}

fn build_desktop(options: &BuildOptions, output: Option<&PathBuf>) -> CliResult<Vec<Artifact>> {
    let workspace_root = std::env::current_dir()?;

    let profile = if options.release {
        Profile::Release
    } else {
        Profile::Debug
    };

    let desktop_builder = DesktopBuilder::new();

    let floors = crate::config::project_floors(&workspace_root)?;
    let mut builder = BuilderContextBuilder::new(workspace_root.clone())
        .floors(floors)
        .platform(Platform::Desktop { target: None })
        .target(options.cargo_target())
        .profile(profile);

    #[cfg(target_os = "macos")]
    {
        builder = builder.bundle(macos_bundle()?);
    }
    #[cfg(target_os = "linux")]
    {
        builder = builder.bundle(linux_bundle(&workspace_root)?);
    }

    // Placed after the bundle-metadata resolution above (not before
    // it): an invalid `flui.toml` is a more specific diagnosis than a
    // missing `Cargo.toml`, and must still win when both are absent/invalid.
    let config = ensure_flui_project(&workspace_root)?;

    if let Some(out) = output {
        builder = builder.output_dir(out.clone());
    }

    let mut ctx = builder.build();

    // On a Mac this build stages the macOS `.app`, signed as `flui build
    // macos` signs it, with every refusal made before the compile.
    let signing = if cfg!(target_os = "macos") {
        let planned = apple_plan(
            &ctx,
            BundlePlatform::Macos,
            BuildTarget::Desktop.target_triple(),
            config.as_ref(),
            options,
        )?;
        let signing = planned.plan.signing();
        ctx.apple_signing = Some(planned.plan);
        Some(signing)
    } else {
        None
    };

    if options.pgo {
        let host = DesktopBuilder::detect_host_target(&ctx.workspace_root)?;
        ctx.guide = Some(training::guide(&ctx, &host)?);
    }

    std::fs::create_dir_all(&ctx.output_dir)?;

    let spinner = ui::spinner();
    spinner.start("Building Desktop binary...");

    ui::emit("build.phase", &serde_json::json!({ "name": "validate" }));
    spinner.start("Validating Desktop environment...");
    DesktopBuilder::validate_environment().context("desktop environment validation failed")?;

    ui::emit("build.phase", &serde_json::json!({ "name": "build_rust" }));
    spinner.start("Building binary...");
    let artifacts =
        block_on(desktop_builder.build_rust(&ctx)).context("failed to build the binary")?;

    ui::emit(
        "build.phase",
        &serde_json::json!({ "name": "build_platform" }),
    );
    spinner.start("Copying binary...");
    let final_artifacts =
        DesktopBuilder::build_platform(&ctx, &artifacts).context("failed to copy binary")?;

    spinner.stop(format!("{} Desktop binary built", style("✓").green()));

    let kind = if cfg!(target_os = "macos") {
        "app-bundle"
    } else {
        "binary"
    };
    let artifact = Artifact::new(kind, final_artifacts.app_binary, final_artifacts.size_bytes);
    Ok(vec![match signing {
        Some(signing) => artifact.signed(ArtifactSigning::Apple(signing)),
        None => artifact,
    }])
}

fn build_specific_platform(
    target: BuildTarget,
    options: &BuildOptions,
    output: Option<&PathBuf>,
) -> CliResult<Vec<Artifact>> {
    if target == BuildTarget::Macos && options.universal {
        return build_macos_universal(options, output);
    }
    if options.notarize && !cfg!(target_os = "macos") {
        return Err(CliError::Unsupported {
            what: "--notarize on this host".into(),
            reason: "only a Mac stages and signs the .app that Apple notarises".into(),
        });
    }

    let target_triple = target.target_triple();
    let workspace_root = std::env::current_dir()?;

    let profile = if options.release {
        Profile::Release
    } else {
        Profile::Debug
    };

    let desktop_builder = DesktopBuilder::new();

    let floors = crate::config::project_floors(&workspace_root)?;
    let mut builder = BuilderContextBuilder::new(workspace_root.clone())
        .floors(floors)
        .platform(Platform::Desktop {
            target: Some(target_triple.to_string()),
        })
        .target(options.cargo_target())
        .profile(profile);

    if target == BuildTarget::Macos {
        builder = builder.bundle(macos_bundle()?);
    }
    if target == BuildTarget::Linux {
        builder = builder.bundle(linux_bundle(&workspace_root)?);
    }

    // See the matching comment in `build_desktop`: bundle-metadata parse
    // errors must still take priority over a missing `Cargo.toml`.
    let config = project_of(&workspace_root, options)?;

    if let Some(out) = output {
        builder = builder.output_dir(out.clone());
    }

    let mut ctx = builder.build();

    // A Mac host stages a `.app`, signed as `[signing.apple]` asks, with
    // every refusal made before the application compiles; a dry run shows
    // that plan on any host. Another host stages no bundle, so it resolves
    // no plan and says the executable it copies is not signed.
    let signing = if target == BuildTarget::Macos && (cfg!(target_os = "macos") || options.dry_run)
    {
        let planned = apple_plan(
            &ctx,
            BundlePlatform::Macos,
            target_triple,
            config.as_ref(),
            options,
        )?;
        if options.dry_run {
            show_plan(&planned, &ctx.output_dir)?;
            return Ok(Vec::new());
        }
        let signing = if options.notarize {
            let account = config.as_ref().and_then(|config| config.app_store.as_ref());
            ctx.notary = Some(
                Notary::resolve(&planned.plan, account, &ctx.workspace_root)
                    .map_err(BuildError::from)?,
            );
            Signature::Notarised
        } else {
            planned.plan.signing()
        };
        ctx.apple_signing = Some(planned.plan);
        Some(signing)
    } else if target == BuildTarget::Macos
        && let Some(remark) = unbundled_signing_remark(config.as_ref(), false)
    {
        ui::remark(remark)?;
        // No bundle is staged: `macos_artifact` reports the executable unsigned.
        None
    } else {
        None
    };

    // Every refusal the project or the host decides of the package is made
    // here, before the application compiles; a tool's own failure is all
    // that can come after.
    let msix = if options.msix {
        Some(msix_plan(&ctx, target_triple)?)
    } else {
        None
    };
    let linux = if target == BuildTarget::Linux {
        linux_plan(&ctx, target_triple, config.as_ref(), options)?
    } else {
        None
    };

    if options.pgo {
        ctx.guide = Some(training::guide(&ctx, target_triple)?);
    }

    std::fs::create_dir_all(&ctx.output_dir)?;

    let spinner = ui::spinner();
    spinner.start(format!("Building for target: {target_triple}..."));

    ui::emit("build.phase", &serde_json::json!({ "name": "validate" }));
    spinner.start("Validating environment...");
    DesktopBuilder::validate_environment().context("environment validation failed")?;

    ui::emit("build.phase", &serde_json::json!({ "name": "build_rust" }));
    spinner.start("Building...");
    let artifacts = block_on(desktop_builder.build_rust(&ctx)).context("failed to build")?;

    ui::emit(
        "build.phase",
        &serde_json::json!({ "name": "build_platform" }),
    );
    spinner.start(if options.notarize {
        "Signing, then waiting for Apple's notary service..."
    } else {
        "Copying artifacts..."
    });
    let final_artifacts =
        DesktopBuilder::build_platform(&ctx, &artifacts).context("failed to copy artifacts")?;

    spinner.stop(format!(
        "{} {} binary built",
        style("✓").green(),
        target_triple
    ));

    let package = match msix {
        Some(plan) => {
            ui::emit("build.phase", &serde_json::json!({ "name": "package" }));
            spinner.start("Packaging MSIX...");
            let package = plan.package(&final_artifacts.app_binary)?;
            spinner.stop(format!("{} MSIX package built", style("✓").green()));
            ui::info(logo_sources(&package.logos))?;
            Some(
                Artifact::new("msix", package.path, package.size_bytes)
                    .with_label("MSIX package")
                    .signed(ArtifactSigning::Msix(package.signing)),
            )
        }
        None => None,
    };
    let linux_packages = match linux {
        Some(plan) => {
            ui::emit("build.phase", &serde_json::json!({ "name": "package" }));
            spinner.start("Packaging for Linux...");
            let packages = plan.package(&final_artifacts.app_binary)?;
            spinner.stop(format!("{} Linux packages built", style("✓").green()));
            packages
        }
        None => Vec::new(),
    };
    let artifact = if target == BuildTarget::Macos {
        macos_artifact(
            final_artifacts.app_binary,
            final_artifacts.size_bytes,
            signing,
            config.as_ref(),
            false,
        )
    } else {
        Artifact::new(
            "binary",
            final_artifacts.app_binary,
            final_artifacts.size_bytes,
        )
    };
    Ok(std::iter::once(artifact)
        .chain(package)
        .chain(linux_packages.into_iter().map(|package| {
            Artifact::new(package.format.kind(), package.path, package.size_bytes)
                .with_label(package.format.label())
        }))
        .collect::<Vec<Artifact>>())
}

/// The MSIX package of the project in `ctx.workspace_root`, the directory
/// whose `flui.toml` the build syncs and whose assets it packages, for
/// `triple`: every refusal the project or the host decides, made before
/// anything compiles. Says so when it will be a test package.
fn msix_plan(ctx: &BuilderContext, triple: &str) -> CliResult<msix::Plan> {
    let root = &ctx.workspace_root;
    let project = crate::config::project_at(root)?
        .ok_or_else(|| BuildError::from(msix::Error::NoProject { dir: root.clone() }))?;
    let search = ToolSearch::of_this_host();
    let declared =
        DeclaredPackage::try_new(&project, ctx.profile, triple, search.windows, &|name| {
            std::env::var_os(name)
        })
        .map_err(BuildError::from)?;
    let test_package = declared.identity().is_test_package();
    let selected = block_on(cargo::select_target(root, &ctx.target))?;
    let declarations = DesktopBuilder::declarations_before_build(ctx, &selected, triple)?;
    let plan = msix::Plan::try_new(declared, &declarations, &ctx.output_dir, &search)?;
    if test_package {
        ui::remark(
            "No [signing.windows] publisher in flui.toml: the MSIX package is a test package, \
             installed with `Add-AppxPackage -AllowUnsigned`",
        )?;
    }
    Ok(plan)
}

/// The packages `options` asks for of the Linux application `ctx` builds for
/// `triple`: every refusal the project or the host decides, made before
/// anything compiles. `None` when it asks for none.
fn linux_plan(
    ctx: &BuilderContext,
    triple: &str,
    config: Option<&crate::config::FluiConfig>,
    options: &BuildOptions,
) -> CliResult<Option<linux_package::Plan>> {
    let formats: Vec<Format> = [
        (options.appimage, Format::AppImage),
        (options.flatpak, Format::Flatpak),
    ]
    .into_iter()
    .filter_map(|(asked, format)| asked.then_some(format))
    .collect();
    if formats.is_empty() {
        return Ok(None);
    }
    let bundle = ctx
        .bundle
        .clone()
        .expect("BUG: a Linux build names its application");
    let selected = block_on(cargo::select_target(&ctx.workspace_root, &ctx.target))?;
    let request = linux_package::Request {
        formats: &formats,
        triple,
        executable: selected.name(),
        output_dir: &ctx.output_dir,
        permissions: config.map_or_default(|config| config.linux.flatpak_permissions.clone()),
        appimage_runtime: std::env::var_os(linux_package::APPIMAGE_RUNTIME_ENV),
        find: &|tool| which::which(tool).is_ok(),
        tool: &mut linux_package::run_tool,
    };
    let declarations = DesktopBuilder::declarations_before_build(ctx, &selected, triple)?;
    let assets = crate::build::assets::of_project(&ctx.workspace_root)?;
    Ok(Some(linux_package::Plan::try_new(
        request,
        bundle,
        declarations,
        assets,
    )?))
}

/// Which logos an MSIX package carries: the project's own or FLUI's.
fn logo_sources(logos: &[(Logo, LogoSource)]) -> String {
    let named: Vec<String> = logos
        .iter()
        .map(|(logo, source)| {
            let from = match source {
                LogoSource::Project => "platforms/windows/Assets",
                LogoSource::Default => "FLUI's default",
            };
            format!("{} ({from})", logo.file_name())
        })
        .collect();
    format!("MSIX logos: {}", named.join(", "))
}

/// Build one macOS executable carrying both `arm64` and `x86_64` slices.
///
/// Each slice is a separate cargo invocation (there is no "fat" Rust target);
/// `lipo -create` then fuses the two Mach-O files into a single universal
/// binary. Both slices land in arch-specific scratch subdirectories, and only
/// the fused artifact is promoted to the caller's output directory.
fn build_macos_universal(
    options: &BuildOptions,
    output: Option<&PathBuf>,
) -> CliResult<Vec<Artifact>> {
    const SLICES: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

    let workspace_root = std::env::current_dir()?;
    let config = ensure_flui_project(&workspace_root)?;

    let spinner = ui::spinner();
    spinner.start("Building universal macOS binary (arm64 + x86_64)...");
    ui::remark(
        "This fuses both architecture slices into one executable with `lipo`; \
         the result is not an .app bundle, unlike a plain `flui build macos`.",
    )?;
    if let Some(remark) = unbundled_signing_remark(config.as_ref(), true) {
        ui::remark(remark)?;
    }

    let profile = if options.release {
        Profile::Release
    } else {
        Profile::Debug
    };

    let floors = crate::config::project_floors(&workspace_root)?;
    let mut builder = BuilderContextBuilder::new(workspace_root.clone())
        .floors(floors)
        .platform(Platform::Desktop {
            target: Some(SLICES[0].to_string()),
        })
        .target(options.cargo_target())
        .profile(profile);

    if let Some(out) = output {
        builder = builder.output_dir(out.clone());
    }
    let ctx = builder.build();
    let output_dir = ctx.output_dir;
    std::fs::create_dir_all(&output_dir)?;
    let scratch = output_dir.join(".slices");

    let mut slice_paths = Vec::new();
    for triple in SLICES {
        let slice_dir = scratch.join(triple);
        std::fs::create_dir_all(&slice_dir)?;

        spinner.start(format!("Building {triple}..."));
        ui::emit(
            "build.phase",
            &serde_json::json!({ "name": "build_rust", "slice": triple }),
        );

        let builder_inst = DesktopBuilder::new();
        let floors = crate::config::project_floors(&workspace_root)?;
        let slice_ctx = BuilderContextBuilder::new(workspace_root.clone())
            .floors(floors)
            .platform(Platform::Desktop {
                target: Some(triple.to_string()),
            })
            .target(options.cargo_target())
            .profile(profile)
            .output_dir(slice_dir)
            .build();

        DesktopBuilder::validate_environment().context("environment validation failed")?;
        let artifacts = block_on(builder_inst.build_rust(&slice_ctx))
            .with_context(|| format!("failed to build {triple}"))?;
        let final_artifacts = DesktopBuilder::build_platform(&slice_ctx, &artifacts)
            .with_context(|| format!("failed to stage {triple}"))?;
        slice_paths.push(final_artifacts.app_binary);
    }

    let fused_name = slice_paths
        .first()
        .and_then(|p| p.file_name())
        .ok_or_else(|| crate::error::CliError::BuildFailed {
            platform: "macos".to_string(),
            details: "a slice has no file name".to_string(),
        })?;
    let fused = output_dir.join(fused_name);

    ui::emit(
        "build.phase",
        &serde_json::json!({ "name": "build_platform" }),
    );
    spinner.start("Fusing slices with lipo...");
    let mut args: Vec<String> = vec!["-create".to_string()];
    args.extend(slice_paths.iter().map(|p| p.display().to_string()));
    args.push("-output".to_string());
    args.push(fused.display().to_string());
    let status = std::process::Command::new("lipo")
        .args(&args)
        .status()
        .map_err(|error| crate::build::util::not_started("lipo", "lipo -create", error))?;
    if !status.success() {
        return Err(crate::error::CliError::BuildFailed {
            platform: "macos".to_string(),
            details: "lipo failed to fuse the arch slices".to_string(),
        });
    }

    // Each slice staged its assets beside itself in the scratch directory;
    // the fused binary reads them beside itself (ADR-0384 §3).
    crate::build::assets::of_project(&workspace_root)
        .and_then(|assets| crate::build::assets::stage(&assets, &output_dir))
        .map_err(|error| crate::error::CliError::BuildFailed {
            platform: "macos".to_string(),
            details: format!("failed to stage the assets: {error}"),
        })?;
    let _ = std::fs::remove_dir_all(&scratch);
    let size_bytes = std::fs::metadata(&fused)?.len();

    spinner.stop(format!("{} Universal binary built", style("✓").green()));

    // A project that asks for signing reads in `--json` that this one is not.
    Ok(vec![macos_artifact(
        fused,
        size_bytes,
        None,
        config.as_ref(),
        true,
    )])
}

#[cfg(test)]
mod tests {
    use super::{Artifact, ArtifactSigning, BuildOptions, validate_options};
    use crate::BuildTarget;
    use crate::build::android_signing::PackageSigning;
    use crate::build::apple_signing::Signature;
    use crate::build::msix;
    use crate::error::CliError;

    /// `--dry-run` is refused, naming the flag, for every platform but iOS
    /// and macOS, and for a build that stages no bundle, before any build
    /// work.
    #[test]
    fn a_dry_run_is_refused_where_no_bundle_is_signed() {
        let dry_run = BuildOptions {
            dry_run: true,
            ..BuildOptions::default()
        };
        assert!(validate_options(BuildTarget::Ios, &dry_run).is_ok());
        assert!(validate_options(BuildTarget::Macos, &dry_run).is_ok());
        let refused = |target, options: &BuildOptions| {
            matches!(
                validate_options(target, options),
                Err(CliError::Usage(message)) if message.contains("--dry-run")
            )
        };
        for target in [
            BuildTarget::Android,
            BuildTarget::Web,
            BuildTarget::Windows,
            BuildTarget::Linux,
            BuildTarget::Desktop,
        ] {
            assert!(refused(target, &dry_run), "{target}");
        }
        let library = BuildOptions {
            library: true,
            ..dry_run.clone()
        };
        let universal = BuildOptions {
            universal: true,
            ..dry_run
        };
        assert!(refused(BuildTarget::Ios, &library));
        assert!(refused(BuildTarget::Macos, &universal));
        // The refusal names the targets that take the flag and says nothing
        // of what the refused one signs: `flui build desktop` signs the
        // `.app` it stages on a Mac.
        let Err(CliError::Usage(message)) = validate_options(
            BuildTarget::Desktop,
            &BuildOptions {
                dry_run: true,
                ..BuildOptions::default()
            },
        ) else {
            panic!("a dry run of `flui build desktop` is refused");
        };
        assert_eq!(
            message,
            "--dry-run shows how an iOS or macOS bundle is signed, and only `flui build ios` and \
             `flui build macos` take it: pass it with `flui build ios --dry-run` or `flui build \
             macos --dry-run`, not with `flui build desktop`"
        );
    }

    /// A macOS build that stages no bundle, a universal one on any host or
    /// any build off a Mac, says its executable is not signed when
    /// `[signing.apple]` names an identity, and says nothing otherwise.
    #[test]
    fn an_unbundled_mac_build_says_it_signs_nothing() {
        let config = |table: &str| {
            toml::from_str::<crate::config::FluiConfig>(&format!(
                "[app]\nname = \"a\"\nversion = \"0.1.0\"\nid = \"com.example.a\"\n{table}"
            ))
            .expect("a flui.toml")
        };
        let signing = config("[signing.apple]\nidentity = \"-\"\n");
        let team_only = config("[signing.apple]\nteam = \"ABCDE12345\"\n");
        let none = config("");
        assert!(
            super::unbundled_signing_remark(Some(&signing), true)
                .is_some_and(|remark| remark.contains("--universal delivers a bare executable"))
        );
        assert!(
            super::unbundled_signing_remark(Some(&signing), false)
                .is_some_and(|remark| remark.contains("this host copies the bare executable"))
        );
        for config in [Some(&team_only), Some(&none), None] {
            for universal in [true, false] {
                assert_eq!(super::unbundled_signing_remark(config, universal), None);
            }
        }

        // The `--json` artifact: a bare executable is a `binary`, reported
        // `unsigned` when the project asks for signing (a universal one is
        // labelled so), and the `.app` a Mac
        // staged is an `app-bundle` signed as its plan says. Linux compiles
        // no macOS executable, so this is the artifact `build.done` carries
        // there only in this test.
        let artifact = |staged, config, universal| {
            let artifact = super::macos_artifact("dist/notes".into(), 7, staged, config, universal);
            let json = artifact.to_json();
            (
                json["kind"].as_str().map(str::to_owned),
                json.get("signing")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                artifact.display_kind(),
            )
        };
        let owned = |text: &str| Some(text.to_owned());
        assert_eq!(
            artifact(None, Some(&signing), false),
            (owned("binary"), owned("unsigned"), "binary")
        );
        assert_eq!(
            artifact(None, Some(&signing), true),
            (
                owned("binary"),
                owned("unsigned"),
                "universal binary (not bundled)"
            )
        );
        assert_eq!(
            artifact(None, Some(&team_only), false),
            (owned("binary"), None, "binary")
        );
        assert_eq!(
            artifact(Some(Signature::AdHoc), Some(&signing), false),
            (owned("app-bundle"), owned("ad-hoc"), "app-bundle")
        );
    }

    /// `--msix` is refused, naming the flag, for every platform but Windows,
    /// before any build work.
    #[test]
    fn msix_is_refused_for_any_platform_but_windows() {
        let msix = BuildOptions {
            msix: true,
            ..BuildOptions::default()
        };
        assert!(validate_options(BuildTarget::Windows, &msix).is_ok());
        for target in [
            BuildTarget::Linux,
            BuildTarget::Macos,
            BuildTarget::Desktop,
            BuildTarget::Android,
            BuildTarget::Ios,
            BuildTarget::Web,
        ] {
            let refused = validate_options(target, &msix);
            assert!(
                matches!(&refused, Err(CliError::Usage(message)) if message.contains("--msix")),
                "{target}: {refused:?}"
            );
        }
    }

    /// `--ipa` is refused, naming the flag, for every platform but iOS, and on
    /// iOS where the build makes no bundle a device runs, before any build
    /// work.
    #[test]
    fn an_ipa_archives_an_ios_device_application() {
        let ipa = BuildOptions {
            ipa: true,
            ..BuildOptions::default()
        };
        assert!(validate_options(BuildTarget::Ios, &ipa).is_ok());
        let refused = |target: BuildTarget, options: &BuildOptions| {
            let answer = validate_options(target, options);
            assert!(
                matches!(&answer, Err(CliError::Usage(message)) if message.contains("--ipa")),
                "{target}: {answer:?}"
            );
        };
        for target in [
            BuildTarget::Android,
            BuildTarget::Linux,
            BuildTarget::Macos,
            BuildTarget::Windows,
            BuildTarget::Desktop,
            BuildTarget::Web,
        ] {
            refused(target, &ipa);
        }
        refused(
            BuildTarget::Ios,
            &BuildOptions {
                library: true,
                ..ipa.clone()
            },
        );
        refused(
            BuildTarget::Ios,
            &BuildOptions {
                simulator: Some("booted".to_owned()),
                ..ipa
            },
        );
    }

    /// `--appimage` and `--flatpak` are refused, naming the flag, for every
    /// target but Linux, before any build work.
    #[test]
    fn linux_packages_are_refused_for_any_other_platform() {
        let asked = [
            BuildOptions {
                appimage: true,
                ..BuildOptions::default()
            },
            BuildOptions {
                flatpak: true,
                ..BuildOptions::default()
            },
        ];
        for (options, flag) in asked.iter().zip(["--appimage", "--flatpak"]) {
            assert!(validate_options(BuildTarget::Linux, options).is_ok());
            for target in [
                BuildTarget::Desktop,
                BuildTarget::Macos,
                BuildTarget::Windows,
            ] {
                let answer = validate_options(target, options);
                assert!(
                    matches!(&answer, Err(CliError::Usage(message)) if message.contains(flag)),
                    "{target}: {answer:?}"
                );
            }
        }
    }

    /// `--notarize` is refused, naming the flag, for every target but the one
    /// that delivers a signed `.app`, before any build work.
    #[test]
    fn only_a_mac_application_is_notarised() {
        let options = |universal: bool, dry_run: bool| BuildOptions {
            notarize: true,
            universal,
            dry_run,
            ..BuildOptions::default()
        };
        assert!(validate_options(BuildTarget::Macos, &options(false, false)).is_ok());
        for (target, options) in [
            (BuildTarget::Ios, options(false, false)),
            (BuildTarget::Windows, options(false, false)),
            (BuildTarget::Desktop, options(false, false)),
            (BuildTarget::Macos, options(true, false)),
            (BuildTarget::Macos, options(false, true)),
        ] {
            let answer = validate_options(target, &options);
            assert!(
                matches!(&answer, Err(CliError::Usage(message)) if message.contains("--notarize")),
                "{target}: {answer:?}"
            );
        }
    }

    /// A host that stages no `.app` refuses `--notarize` instead of copying an
    /// executable Apple never read.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_host_without_a_mac_bundle_notarises_none() {
        let options = BuildOptions {
            notarize: true,
            ..BuildOptions::default()
        };
        let answer = super::build_specific_platform(BuildTarget::Macos, &options, None)
            .map(|artifacts| artifacts.len());
        assert!(
            matches!(&answer, Err(CliError::Unsupported { what, .. }) if what.contains("--notarize")),
            "{answer:?}"
        );
    }

    /// A Linux build shows the icon and the menu sections `flui.toml` names; a
    /// directory without one is packaged under its own name, with no icon.
    #[test]
    fn a_linux_build_takes_the_icon_and_the_sections_the_project_names() {
        let project = tempfile::tempdir().expect("a project");
        std::fs::write(
            project.path().join("flui.toml"),
            "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n\
             icon = \"icon.png\"\n\
             [linux]\ncategories = [\"Office\"]\n",
        )
        .expect("a flui.toml");
        let refused = super::linux_bundle(project.path()).expect_err("no icon yet");
        let said = format!("{refused:?}");
        assert!(said.contains("[app] icon"), "{said}");
        crate::build::app_icon::sample()
            .write(&project.path().join("icon.png"))
            .expect("the icon");
        let bundle = super::linux_bundle(project.path()).expect("a bundle");
        assert_eq!(bundle.identifier, "com.example.notes");
        assert!(bundle.icon.is_some());
        assert_eq!(Vec::from(bundle.categories), ["Office"]);

        let bare = tempfile::tempdir().expect("a directory");
        let bundle = super::linux_bundle(bare.path()).expect("a bundle");
        assert!(bundle.icon.is_none());
        assert_eq!(Vec::from(bundle.categories), ["Utility"]);
    }

    /// `--aab` and `--abi` are refused, naming the flag, for every platform but
    /// Android, and a bundle Google Play takes no update from, 32-bit
    /// libraries without the 64-bit ones, before any build work.
    #[test]
    fn android_packages_are_refused_where_no_store_takes_them() {
        let options = |aab: bool, abis: &[&str]| BuildOptions {
            aab,
            abis: abis.iter().map(|abi| (*abi).to_owned()).collect(),
            ..BuildOptions::default()
        };
        for target in [
            BuildTarget::Linux,
            BuildTarget::Macos,
            BuildTarget::Windows,
            BuildTarget::Desktop,
            BuildTarget::Ios,
            BuildTarget::Web,
        ] {
            for (flag, given) in [
                ("--aab", options(true, &[])),
                ("--abi", options(false, &["x86_64"])),
            ] {
                let refused = validate_options(target, &given);
                assert!(
                    matches!(&refused, Err(CliError::Usage(message)) if message.contains(flag)),
                    "{target}: {refused:?}"
                );
            }
        }
        for (aab, abis, missing) in [
            (true, &[][..], None),
            (true, &["armeabi-v7a", "arm64-v8a"], None),
            (true, &["armeabi-v7a"], Some("--abi arm64-v8a")),
            (true, &["arm64-v8a", "x86"], Some("--abi x86_64")),
            (false, &["armeabi-v7a"], None),
        ] {
            let answer = validate_options(BuildTarget::Android, &options(aab, abis));
            match (&answer, missing) {
                (Ok(()), None) => {}
                (Err(CliError::Usage(message)), Some(missing)) if message.contains(missing) => {}
                _ => panic!("--aab {aab}, {abis:?}: {answer:?}"),
            }
        }
        assert_eq!(options(false, &[]).android_abis(), ["arm64-v8a"]);
        assert_eq!(
            options(false, &["x86_64", "arm64-v8a", "x86_64"]).android_abis(),
            ["x86_64", "arm64-v8a"]
        );
    }

    /// A `--json` result says how an APK was signed, so a CI job sees a
    /// release signed with the debug key, whether an Apple bundle is signed,
    /// signed ad hoc or unsigned, and whether an MSIX package is signed,
    /// unsigned or a test package; an artifact that is not a package carries
    /// no `signing` field.
    #[test]
    fn the_json_result_says_how_a_package_was_signed() {
        let apk = Artifact::new("apk", "notes-release.apk".into(), 1)
            .signed(ArtifactSigning::Android(PackageSigning::DebugKey));
        assert_eq!(apk.to_json()["signing"], "debug-key");
        let keyed = Artifact::new("apk", "notes-release.apk".into(), 1)
            .signed(ArtifactSigning::Android(PackageSigning::ApplicationKey));
        assert_eq!(keyed.to_json()["signing"], "application-key");
        for (signing, json, shown) in [
            (
                Signature::Signed,
                "signed",
                "signed with the application's certificate",
            ),
            (
                Signature::Notarised,
                "notarised",
                "signed with the application's certificate and notarised",
            ),
            (Signature::AdHoc, "ad-hoc", "signed ad hoc"),
            (Signature::Unsigned, "unsigned", "unsigned"),
        ] {
            let bundle = Artifact::new("app-bundle", "Notes.app".into(), 1)
                .signed(ArtifactSigning::Apple(signing));
            assert_eq!(bundle.to_json()["signing"], json);
            assert_eq!(ArtifactSigning::Apple(signing).to_string(), shown);
        }
        for (signing, json, shown) in [
            (msix::Signing::Signed, "signed", "signed with signtool"),
            (msix::Signing::Unsigned, "unsigned", "unsigned"),
            (
                msix::Signing::TestPackage,
                "test-package",
                "an unsigned test package",
            ),
        ] {
            let package = Artifact::new("msix", "notes.msix".into(), 1)
                .signed(ArtifactSigning::Msix(signing));
            let result = package.to_json();
            assert_eq!(result["kind"], "msix");
            assert_eq!(result["signing"], json);
            assert_eq!(ArtifactSigning::Msix(signing).to_string(), shown);
        }
        assert!(
            Artifact::new("wasm", "app.wasm".into(), 1)
                .to_json()
                .get("signing")
                .is_none()
        );
    }
}
