use crate::BuildTarget;
use crate::build::error::BuildError;
use crate::build::msix::{self, DeclaredPackage, Logo, LogoSource, ToolSearch};
use crate::build::platform::{BuildUnit as CargoBuildUnit, BuilderContext};
use crate::build::{
    AndroidBuilder, AppBundle, BuilderContextBuilder, DesktopBuilder, IosBuilder, Platform,
    Profile, WebBuilder,
};
use crate::error::{CliError, CliResult, ResultExt};
use crate::ui;
use console::style;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Build options collected into a struct to avoid excessive bool parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct BuildOptions {
    /// Build in release mode.
    pub(crate) release: bool,
    /// iOS: Build device and simulator libraries (XCFramework without an Xcode project).
    pub(crate) universal: bool,
    /// Select iOS static-library/XCFramework delivery instead of an application.
    pub(crate) library: bool,
    /// Exact iOS simulator UDID (resolved before compilation).
    pub(crate) simulator: Option<String>,
    /// Build a named example rather than the current package's binary.
    pub(crate) example: Option<String>,
    /// Build a named workspace package's binary.
    pub(crate) package: Option<String>,
    /// Windows: package the application as MSIX.
    pub(crate) msix: bool,
}

impl BuildOptions {
    /// Resolve the cargo unit this build selects.
    ///
    /// `--example` and `--package` are mutually exclusive (rejected by
    /// `validate_options`); neither given is the generated-project default:
    /// the current directory's own binary.
    fn cargo_target(&self) -> CargoBuildUnit {
        if self.library {
            return CargoBuildUnit::Library {
                package: self.package.clone(),
            };
        }
        match (&self.example, &self.package) {
            (Some(example), _) => CargoBuildUnit::Example(example.clone()),
            (None, Some(package)) => CargoBuildUnit::Package(package.clone()),
            (None, None) => CargoBuildUnit::DefaultBinary,
        }
    }

    /// The cargo unit's kind and name, for the `build.start` JSON event.
    fn unit_descriptor(&self) -> (&'static str, Option<String>) {
        if self.library {
            return ("lib", self.package.clone());
        }
        match (&self.example, &self.package) {
            (Some(example), _) => ("example", Some(example.clone())),
            (None, Some(package)) => ("package", Some(package.clone())),
            (None, None) => ("bin", None),
        }
    }
}

/// How a package artifact is signed: its `signing` in the `--json` result,
/// one value per state (`debug-key`, `application-key` for an APK;
/// `signed`, `unsigned`, `test-package` for an MSIX package).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
enum ArtifactSigning {
    Apk(crate::build::android_signing::PackageSigning),
    Msix(msix::Signing),
}

impl std::fmt::Display for ArtifactSigning {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Apk(signing) => signing.fmt(formatter),
            Self::Msix(signing) => signing.fmt(formatter),
        }
    }
}

/// One artifact a build produced: reported in human output (path + size) and
/// in the `build.done` JSON event.
struct Artifact {
    /// `"binary"` | `"app-bundle"` | `"apk"` | `"msix"` | `"xcframework"` | `"wasm"` |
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
    /// How a package is signed (the APK's key, or whether the MSIX package
    /// is signed, unsigned or a test package), which a CI job reads from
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
/// line with the application identifier there, before anything compiles.
fn ensure_flui_project(root: &Path) -> CliResult<()> {
    if root.join("Cargo.toml").is_file() {
        let manifest = root.join("flui.toml");
        if manifest.is_file() {
            let config = crate::config::FluiConfig::load_from(&manifest)?;
            crate::config::sync_app_id_env(root, &config)?;
        }
        Ok(())
    } else {
        Err(CliError::NotFluiProject {
            reason: "Cargo.toml not found".into(),
        })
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
/// `--lib`/`--example` and `--universal`/`--simulator` are *not* checked
/// here: clap's own `conflicts_with` on those arguments (see `main.rs`)
/// already rejects them, before this function ever runs. Duplicating that
/// check here would be dead code.
fn validate_options(target: BuildTarget, options: &BuildOptions) -> CliResult<()> {
    if target == BuildTarget::Android && (options.example.is_some() || options.package.is_some()) {
        return Err(CliError::Usage(
            "Android APK builds select the current package's library; --example and --package are unsupported".into(),
        ));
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
    if options.msix && target != BuildTarget::Windows {
        return Err(CliError::Usage(
            "--msix is a Windows-only option; pass it with `flui build windows --msix`".into(),
        ));
    }
    if options.example.is_some() && options.package.is_some() {
        return Err(CliError::Usage(
            "--example and --package are mutually exclusive: choose one build unit".into(),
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

/// The application's identity for a Linux build, as `macos_bundle` resolves
/// it: the name its desktop entry shows and, when `flui.toml` declares it,
/// the identifier the entry and its MIME types are installed under (without
/// one, the executable names them: `linux_desktop`).
fn linux_bundle() -> CliResult<AppBundle> {
    let root = std::env::current_dir().context("failed to resolve application directory")?;
    bundle_at(&root, crate::app_id::AppId::desktop_entry_id)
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
    spinner.start("Building Android APK...");

    let profile = if options.release {
        Profile::Release
    } else {
        Profile::Debug
    };

    // Before SDK discovery: a refused `flui.toml` needs no SDK to report.
    let floors = crate::config::project_floors(&workspace_root)?;
    let android_builder =
        AndroidBuilder::new(&workspace_root).context("failed to initialize Android builder")?;

    let mut builder = BuilderContextBuilder::new(workspace_root)
        .floors(floors)
        .platform(Platform::Android {
            targets: vec!["arm64-v8a".to_string()],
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
        .validate_environment("arm64-v8a", profile)
        .context("Android environment validation failed")?;

    ui::emit("build.phase", &serde_json::json!({ "name": "build_rust" }));
    spinner.start("Building Rust libraries...");
    let artifacts =
        block_on(android_builder.build_rust(&ctx)).context("failed to build Rust libraries")?;

    ui::emit(
        "build.phase",
        &serde_json::json!({ "name": "build_platform" }),
    );
    spinner.start("Building APK...");
    let package = block_on(android_builder.build_platform(&ctx, &artifacts))
        .context("failed to build APK")?;

    spinner.stop(format!("{} Android APK built", style("✓").green()));

    Ok(vec![
        Artifact::new("apk", package.apk.app_binary, package.apk.size_bytes)
            .signed(ArtifactSigning::Apk(package.signing)),
    ])
}

fn build_ios(options: &BuildOptions, output: Option<&PathBuf>) -> CliResult<Vec<Artifact>> {
    let workspace_root = std::env::current_dir()?;
    ensure_flui_project(&workspace_root)?;

    let spinner = ui::spinner();
    spinner.start("Building iOS Rust target...");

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
    let ctx = builder.build();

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

    let kind = if options.library {
        "xcframework"
    } else {
        "app-bundle"
    };
    Ok(vec![Artifact::new(
        kind,
        final_artifacts.app_binary,
        final_artifacts.size_bytes,
    )])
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
        builder = builder.bundle(linux_bundle()?);
    }

    // Placed after the bundle-metadata resolution above (not before
    // it): an invalid `flui.toml` is a more specific diagnosis than a
    // missing `Cargo.toml`, and must still win when both are absent/invalid.
    ensure_flui_project(&workspace_root)?;

    if let Some(out) = output {
        builder = builder.output_dir(out.clone());
    }

    let ctx = builder.build();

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
    Ok(vec![Artifact::new(
        kind,
        final_artifacts.app_binary,
        final_artifacts.size_bytes,
    )])
}

fn build_specific_platform(
    target: BuildTarget,
    options: &BuildOptions,
    output: Option<&PathBuf>,
) -> CliResult<Vec<Artifact>> {
    if target == BuildTarget::Macos && options.universal {
        return build_macos_universal(options, output);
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
        builder = builder.bundle(linux_bundle()?);
    }

    // See the matching comment in `build_desktop`: bundle-metadata parse
    // errors must still take priority over a missing `Cargo.toml`.
    ensure_flui_project(&workspace_root)?;

    if let Some(out) = output {
        builder = builder.output_dir(out.clone());
    }

    let ctx = builder.build();

    // Every refusal the project or the host decides of the package is made
    // here, before the application compiles; a tool's own failure is all
    // that can come after.
    let msix = if options.msix {
        Some(msix_plan(&ctx, target_triple)?)
    } else {
        None
    };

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
    spinner.start("Copying artifacts...");
    let final_artifacts =
        DesktopBuilder::build_platform(&ctx, &artifacts).context("failed to copy artifacts")?;

    spinner.stop(format!(
        "{} {} binary built",
        style("✓").green(),
        target_triple
    ));

    let kind = if target == BuildTarget::Macos {
        "app-bundle"
    } else {
        "binary"
    };
    let mut built = Vec::new();
    if let Some(plan) = msix {
        ui::emit("build.phase", &serde_json::json!({ "name": "package" }));
        spinner.start("Packaging MSIX...");
        let package = plan.package(&final_artifacts.app_binary)?;
        spinner.stop(format!("{} MSIX package built", style("✓").green()));
        ui::info(logo_sources(&package.logos))?;
        built.push(
            Artifact::new("msix", package.path, package.size_bytes)
                .with_label("MSIX package")
                .signed(ArtifactSigning::Msix(package.signing)),
        );
    }
    built.insert(
        0,
        Artifact::new(kind, final_artifacts.app_binary, final_artifacts.size_bytes),
    );
    Ok(built)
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
    let declarations = block_on(DesktopBuilder::declarations_before_build(ctx, triple))?;
    let plan = msix::Plan::try_new(declared, &declarations, &ctx.output_dir, &search)?;
    if test_package {
        ui::remark(
            "No [signing.windows] publisher in flui.toml: the MSIX package is a test package, \
             installed with `Add-AppxPackage -AllowUnsigned`",
        )?;
    }
    Ok(plan)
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
    ensure_flui_project(&workspace_root)?;

    let spinner = ui::spinner();
    spinner.start("Building universal macOS binary (arm64 + x86_64)...");
    ui::remark(
        "This fuses both architecture slices into one executable with `lipo`; \
         the result is not an .app bundle, unlike a plain `flui build macos`.",
    )?;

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
        .map_err(|e| crate::error::CliError::BuildFailed {
            platform: "macos".to_string(),
            details: format!("failed to run lipo: {e}"),
        })?;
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

    Ok(vec![
        Artifact::new("binary", fused, size_bytes).with_label("universal binary (not bundled)"),
    ])
}

#[cfg(test)]
mod tests {
    use super::{Artifact, ArtifactSigning, BuildOptions, validate_options};
    use crate::BuildTarget;
    use crate::build::android_signing::PackageSigning;
    use crate::build::msix;
    use crate::error::CliError;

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

    /// A `--json` result says how an APK was signed, so a CI job sees a
    /// release signed with the debug key, and whether an MSIX package is
    /// signed, unsigned or a test package; an artifact that is not a
    /// package carries no `signing` field.
    #[test]
    fn the_json_result_says_how_a_package_was_signed() {
        let apk = Artifact::new("apk", "notes-release.apk".into(), 1)
            .signed(ArtifactSigning::Apk(PackageSigning::DebugKey));
        assert_eq!(apk.to_json()["signing"], "debug-key");
        let keyed = Artifact::new("apk", "notes-release.apk".into(), 1)
            .signed(ArtifactSigning::Apk(PackageSigning::ApplicationKey));
        assert_eq!(keyed.to_json()["signing"], "application-key");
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
