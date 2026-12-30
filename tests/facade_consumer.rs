//! Compile actual downstream packages: this package's own tests can see its
//! implementation dependencies and cannot prove facade-only macro hygiene.
//!
//! Every test here points its consumer at the workspace checkout's `crates/`
//! by path. The published `flui` archive ships this file (its `include`
//! list carries `/tests/**`) but not `crates/`, so from an unpacked archive
//! each test reports itself skipped through [`checkout_root`] rather than
//! failing on a path that was never meant to exist there.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The workspace checkout these consumer projects depend on by path, or
/// `None` — with the reason on stderr — when this test runs from somewhere
/// without one (an unpacked crates.io archive).
fn checkout_root() -> Option<&'static Path> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    if root.join("crates").is_dir() {
        Some(root)
    } else {
        eprintln!(
            "skipped: {} has no `crates/` directory, so there is no workspace checkout for \
             the consumer project to depend on (running from a packaged archive?)",
            root.display()
        );
        None
    }
}

/// The workspace's target directory as Cargo itself resolves it —
/// `CARGO_TARGET_DIR`, a configured `build.target-dir`, or `<root>/target` —
/// so the consumer checks' separate cache (a subdirectory of it, never the
/// directory itself) follows a relocated target instead of rebuilding from
/// cold inside every checkout.
fn workspace_target_dir(root: &Path) -> PathBuf {
    cargo_metadata::MetadataCommand::new()
        .current_dir(root)
        .no_deps()
        .other_options(vec!["--offline".to_string()])
        .exec()
        .expect("run cargo metadata for the workspace target directory")
        .target_directory
        .into_std_path_buf()
}

fn dependency(package: &str, path: &Path, defaults: bool) -> toml::Value {
    let mut value = toml::Table::new();
    value.insert("package".into(), package.into());
    value.insert("path".into(), path.to_str().expect("UTF-8 checkout").into());
    value.insert("default-features".into(), defaults.into());
    value.into()
}

/// The facade at `root`, without its defaults, with `features` on.
fn facade_with_features(root: &Path, features: &[&str]) -> toml::Value {
    let mut framework = dependency("flui", root, false);
    framework
        .as_table_mut()
        .expect("framework dependency table")
        .insert(
            "features".into(),
            toml::Value::Array(features.iter().map(|&feature| feature.into()).collect()),
        );
    framework
}

fn consumer_project(
    dependencies: toml::Table,
    dev_dependencies: Option<toml::Table>,
    source: &str,
) -> tempfile::TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let project = tempfile::tempdir().expect("create external consumer directory");
    std::fs::create_dir(project.path().join("src")).expect("create source directory");
    let mut package = toml::Table::new();
    // Every consumer shares one target directory, and two consumers with the
    // same name and dependencies get the same test binary path: a parallel
    // case would run the other's binary. The directory's name keeps it apart.
    let name = project
        .path()
        .file_name()
        .expect("BUG: a temporary directory has a name")
        .to_string_lossy()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    package.insert("name".into(), format!("facade-consumer-{name}").into());
    package.insert("version".into(), "0.1.0".into());
    package.insert("edition".into(), "2024".into());
    let mut manifest = toml::Table::new();
    manifest.insert("package".into(), package.into());
    manifest.insert("workspace".into(), toml::Table::new().into());
    manifest.insert("dependencies".into(), dependencies.into());
    if let Some(dev_dependencies) = dev_dependencies {
        manifest.insert("dev-dependencies".into(), dev_dependencies.into());
    }
    std::fs::write(
        project.path().join("Cargo.toml"),
        toml::to_string(&manifest).expect("serialize consumer manifest"),
    )
    .expect("write consumer manifest");
    std::fs::write(project.path().join("src/lib.rs"), source).expect("write consumer source");
    // Resolve the new root package offline against versions already locked by
    // FLUI, rather than accidentally testing newer registry releases.
    std::fs::copy(root.join("Cargo.lock"), project.path().join("Cargo.lock"))
        .expect("seed consumer lockfile");
    project
}

fn run_consumer(
    dependencies: toml::Table,
    dev_dependencies: Option<toml::Table>,
    source: &str,
    command: &str,
) -> Output {
    let project = consumer_project(dependencies, dev_dependencies, source);
    run_project(&project, command)
}

/// The target directory every consumer build shares. A consumer build also
/// names `build/` inside it as Cargo's build directory, so a user-wide
/// `build.build-dir` with `{workspace-path-hash}` does not give each temporary
/// project cold intermediates of its own.
fn consumer_cache(root: &Path) -> PathBuf {
    workspace_target_dir(root).join("facade-consumer-check")
}

fn run_project(project: &tempfile::TempDir, command: &str) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // Never reuse the outer Cargo target: its build lock remains held during
    // integration tests. Both cases share this separate cache, serialized by Cargo,
    // and keep their intermediates in it: a user-wide `build.build-dir` with
    // `{workspace-path-hash}` would put each temporary project's under its own
    // hash, compiled cold every run and never removed.
    let cache = consumer_cache(root);
    Command::new(env!("CARGO"))
        .args([command, "--offline", "--all-targets", "--manifest-path"])
        .arg(project.path().join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&cache)
        .env("CARGO_BUILD_BUILD_DIR", cache.join("build"))
        .current_dir(project.path())
        .output()
        .expect("run consumer Cargo check")
}

fn compile_consumer(dependencies: toml::Table, source: &str) -> Output {
    run_consumer(dependencies, None, source, "check")
}

/// The features of the crate `of` in the normal graph of a consumer that
/// depends on `package` (the facade, or `flui-sdk` as a package does), at
/// `path`, with its defaults and `features`.
fn features_of_a_consumer(of: &str, package: &str, path: &Path, features: &[&str]) -> Vec<String> {
    let mut framework = dependency(package, path, true);
    framework
        .as_table_mut()
        .expect("framework dependency table")
        .insert(
            "features".into(),
            toml::Value::Array(features.iter().map(|&feature| feature.into()).collect()),
        );
    let mut dependencies = toml::Table::new();
    dependencies.insert(package.into(), framework);
    let project = consumer_project(dependencies, None, "");
    let output = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--offline",
            "--edges",
            "normal",
            "--prefix",
            "none",
            "--format",
            "{p}|{f}",
        ])
        .current_dir(project.path())
        .output()
        .expect("inspect the consumer's feature graph");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph = String::from_utf8_lossy(&output.stdout);
    let resolved = graph
        .lines()
        .find(|line| line.starts_with(&format!("{of} v")))
        .unwrap_or_else(|| panic!("no `{of}` in the graph:\n{graph}"));
    let (_package, enabled) = resolved
        .split_once('|')
        .expect("the format separates the package from its features");
    enabled
        .split(',')
        .filter(|feature| !feature.is_empty())
        .map(str::to_owned)
        .collect()
}

/// An icon face is in a consumer's binary only where the catalog that draws
/// with it, or the facade feature of its name, asks for it (ADR-0397): the
/// default facade embeds the text face alone, and the `cupertino` catalog,
/// which draws no glyph of its family, does not bring the Cupertino face. A
/// package on `flui-sdk` alone gets each face from the SDK feature of its
/// name.
#[test]
fn an_icon_face_reaches_a_consumer_only_with_its_catalog_or_its_feature() {
    let Some(root) = checkout_root() else { return };
    let sdk = root.join("crates/flui-sdk");
    for (package, path, features, material, cupertino) in [
        ("flui", root, &[][..], false, false),
        ("flui", root, &["material"][..], true, false),
        ("flui", root, &["cupertino"][..], false, false),
        ("flui", root, &["material-icons"][..], true, false),
        ("flui", root, &["cupertino-icons"][..], false, true),
        ("flui", root, &["material", "cupertino"][..], true, false),
        (
            "flui",
            root,
            &["cupertino", "cupertino-icons"][..],
            false,
            true,
        ),
        ("flui-sdk", sdk.as_path(), &[][..], false, false),
        (
            "flui-sdk",
            sdk.as_path(),
            &["material-icons"][..],
            true,
            false,
        ),
        (
            "flui-sdk",
            sdk.as_path(),
            &["cupertino-icons"][..],
            false,
            true,
        ),
    ] {
        let enabled = features_of_a_consumer("flui-painting", package, path, features);
        let has = |feature: &str| enabled.iter().any(|name| name == feature);
        assert!(
            has("bundled-fonts"),
            "the text face with {package} {features:?}: {enabled:?}"
        );
        assert_eq!(
            (has("material-icons"), has("cupertino-icons")),
            (material, cupertino),
            "the icon faces with {package} {features:?}: {enabled:?}"
        );
    }
}

/// The headless host's doubles (`flui_native::testing`, its `scripted` feature)
/// reach a consumer through the facade's `testing` alone, which `golden` turns
/// on too: with every other feature on they do not exist. The compile-fail case
/// `headless_doubles_need_scripted` says how the refusal reads, in a build of
/// this package alone; a workspace build turns `testing` on.
#[test]
fn the_headless_doubles_reach_a_consumer_only_through_testing() {
    let Some(root) = checkout_root() else { return };
    let manifest: toml::Table = std::fs::read_to_string(root.join("Cargo.toml"))
        .expect("read the facade's manifest")
        .parse()
        .expect("the facade's manifest is TOML");
    let features: Vec<&str> = manifest["features"]
        .as_table()
        .expect("the facade's features")
        .keys()
        .map(String::as_str)
        .filter(|feature| !["testing", "golden"].contains(feature))
        .collect();
    assert!(features.contains(&"native"), "{features:?}");
    let scripted = |features: &[&str]| {
        features_of_a_consumer("flui-native", "flui", root, features)
            .iter()
            .any(|feature| feature == "scripted")
    };
    assert!(!scripted(&features), "`scripted` came with {features:?}");
    assert!(scripted(&["testing"]), "`testing` brings no doubles");
}

#[test]
fn ordinary_facade_graph_excludes_test_support() {
    let Some(root) = checkout_root() else { return };
    for defaults in [false, true] {
        let mut dependencies = toml::Table::new();
        dependencies.insert("flui".into(), dependency("flui", root, defaults));
        let project = consumer_project(dependencies, None, "");
        let output = Command::new(env!("CARGO"))
            .args([
                "tree",
                "--offline",
                "--edges",
                "normal",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ])
            .current_dir(project.path())
            .output()
            .expect("inspect normal consumer dependency graph");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let graph = String::from_utf8_lossy(&output.stdout);
        assert!(
            graph.lines().any(|line| line.starts_with("flui v")),
            "{graph}"
        );
        // The facade turns no design system on by default (ADR-0088 §6): a
        // consumer that names no feature gets neither catalog.
        for catalog in ["flui-material ", "flui-cupertino "] {
            assert!(
                !graph.lines().any(|line| line.starts_with(catalog)),
                "`{}` in default={defaults} normal graph:\n{graph}",
                catalog.trim_end()
            );
        }
        assert!(
            !graph.lines().any(|line| line.starts_with("flui-testing ")),
            "test driver in default={defaults} normal graph:\n{graph}"
        );
        assert!(
            !graph.lines().any(|line| line.starts_with("flui-system ")),
            "system capability in default={defaults} normal graph:\n{graph}"
        );
        assert!(
            !graph.lines().any(|line| line.starts_with("flui-webview ")),
            "web pages in default={defaults} normal graph:\n{graph}"
        );
        assert!(
            !graph.lines().any(|line| line.starts_with("flui-video ")),
            "videos in default={defaults} normal graph:\n{graph}"
        );
        assert!(
            !graph
                .lines()
                .any(|line| line.starts_with("flui-hot-reload ")),
            "hot reload in default={defaults} normal graph:\n{graph}"
        );
        // Persisted documents bring no serialization crate: an application
        // encodes its documents with its own. Only the driver agent's service
        // in `flui-runtime` (ADR-0288), which every debug app hosts (ADR-0239),
        // speaks JSON, and `flui-native`'s native capture (`native-capture`), whose
        // recordings that service sends; its code is compiled in debug builds only.
        let dependents = Command::new(env!("CARGO"))
            .args([
                "tree",
                "--offline",
                "--edges",
                "normal",
                "--invert",
                "serde_json",
                "--depth",
                "1",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ])
            .current_dir(project.path())
            .output()
            .expect("inspect what reaches serde_json");
        let dependents = String::from_utf8_lossy(&dependents.stdout);
        let strays: Vec<&str> = dependents
            .lines()
            .skip(1)
            .filter(|line| {
                !line.is_empty()
                    && !line.starts_with("flui-runtime ")
                    && !line.starts_with("flui-native ")
            })
            .collect();
        assert!(
            strays.is_empty(),
            "`serde_json` reached past the driver agent in default={defaults} normal graph: \
             {strays:?}\n{graph}"
        );
    }
}

/// `tracing`'s static maximum level reaches a consumer through the facade's
/// `release-max-level-info` alone (ADR-0398 §1): without it no crate of the
/// normal graph turns a `max_level_*` feature on, and with it the release
/// ceiling is on.
#[test]
fn the_release_ceiling_reaches_tracing_only_through_its_feature() {
    let Some(root) = checkout_root() else { return };
    for (features, ceiling) in [(&[][..], false), (&["release-max-level-info"][..], true)] {
        let mut dependencies = toml::Table::new();
        dependencies.insert("flui".into(), facade_with_features(root, features));
        let project = consumer_project(dependencies, None, "");
        let output = Command::new(env!("CARGO"))
            .args([
                "tree",
                "--offline",
                "--edges",
                "normal",
                "--prefix",
                "none",
                "--format",
                "{p}|{f}",
            ])
            .current_dir(project.path())
            .output()
            .expect("inspect normal consumer dependency graph");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let graph = String::from_utf8_lossy(&output.stdout);
        let Some((_, features_of_tracing)) = graph.lines().find_map(|line| {
            line.starts_with("tracing v")
                .then(|| line.split_once('|'))
                .flatten()
        }) else {
            panic!("no `tracing` in the normal graph:\n{graph}");
        };
        let tracing_features: Vec<&str> = features_of_tracing.split(',').collect();
        assert_eq!(
            tracing_features.contains(&"release_max_level_info"),
            ceiling,
            "{features:?}: {tracing_features:?}"
        );
        assert!(
            !tracing_features.iter().any(
                |feature| feature.contains("max_level") && *feature != "release_max_level_info"
            ),
            "{features:?}: a level feature beyond the facade's: {tracing_features:?}"
        );
    }
}

/// A build without debug assertions and with `flui-log`'s
/// `release-max-level-info` reports a filter that selects DEBUG once, through
/// the subscriber `setup` installs, whichever arm of `setup_with_env_fallback`
/// installs it and whatever the directives say of other targets (ADR-0398
/// §3). A filter at the ceiling, a build without the feature and a setup that
/// finds the slot taken report nothing.
#[test]
fn a_filter_above_the_release_ceiling_is_reported_where_the_log_goes() {
    let Some(root) = checkout_root() else { return };
    const MAIN: &str = r#"
use flui_log::config::LogConfig;
use flui_log::filter::FilterConfig;
use flui_log::ownership::SubscriberPolicy;

fn main() {
    let config = LogConfig::builder()
        .filter(FilterConfig::new("warn,flui_app=debug"))
        .build();
    // A second setup finds the slot this one took: the subscriber it would
    // have installed is not the one that filters.
    if std::env::var_os("FLUI_CONSUMER_SETUP_TWICE").is_some() {
        flui_log::setup(&config, SubscriberPolicy::Auto).expect("the first setup");
    }
    flui_log::setup_with_env_fallback(&config, SubscriberPolicy::Auto)
        .expect("the consumer's directives parse");
}
"#;
    const CEILING: &[&str] = &["release-max-level-info"];
    for (features, rust_log, twice, reports) in [
        (CEILING, None, false, 1),
        // No bare level: only the admitted target lets the report through.
        (CEILING, Some("flui_view=debug"), false, 1),
        (CEILING, Some("off,flui_view=debug"), false, 1),
        // A rejected override: the configuration's own directives are installed.
        (CEILING, Some("flui_view[frame]=debug"), false, 1),
        (CEILING, None, true, 1),
        (CEILING, Some("warn,flui_view=info"), false, 0),
        (&[][..], None, false, 0),
    ] {
        let mut log = dependency("flui-log", &root.join("crates/flui-log"), false);
        log.as_table_mut().expect("dependency table").insert(
            "features".into(),
            toml::Value::Array(features.iter().map(|&feature| feature.into()).collect()),
        );
        let mut dependencies = toml::Table::new();
        dependencies.insert("flui-log".into(), log);
        let project = consumer_project(dependencies, None, "");
        std::fs::write(project.path().join("src/main.rs"), MAIN).expect("write consumer main");
        let mut command = Command::new(env!("CARGO"));
        command
            .args([
                "run",
                "--offline",
                "--release",
                "--quiet",
                "--manifest-path",
            ])
            .arg(project.path().join("Cargo.toml"))
            .arg("--target-dir")
            .arg(consumer_cache(root))
            .env("CARGO_BUILD_BUILD_DIR", consumer_cache(root).join("build"))
            // The ceiling follows `debug_assertions`, which the release
            // profile turns off; the optimizer does not matter here.
            .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "0")
            // The report is matched as text, which colours would split.
            .env("NO_COLOR", "1")
            .current_dir(project.path());
        match rust_log {
            Some(value) => command.env("RUST_LOG", value),
            None => command.env_remove("RUST_LOG"),
        };
        if twice {
            command.env("FLUI_CONSUMER_SETUP_TWICE", "1");
        } else {
            command.env_remove("FLUI_CONSUMER_SETUP_TWICE");
        }
        let case = format!("{features:?} RUST_LOG={rust_log:?} twice={twice}");
        let output = command.output().expect("run the log consumer");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        // FLUI's desktop sink writes to standard output.
        let report: Vec<&str> = stdout
            .lines()
            .filter(|line| line.contains("flui_log::ceiling"))
            .collect();
        assert_eq!(report.len(), reports, "{case}: {stdout}");
        for line in report {
            assert!(
                line.contains("WARN")
                    && line.contains("selected.public=debug")
                    && line.contains("ceiling.public=info"),
                "{case}: {line}"
            );
        }
    }
}

#[test]
fn external_consumers_extend_and_test_through_the_facade() {
    let Some(root) = checkout_root() else { return };
    for alias in ["flui", "ui"] {
        let mut dependencies = toml::Table::new();
        dependencies.insert(alias.into(), dependency("flui", root, false));
        let mut dev_dependencies = toml::Table::new();
        dev_dependencies.insert(alias.into(), facade_with_features(root, &["testing"]));
        let source = rename_facade(include_str!("fixtures/facade_extensions.rs"), alias);
        let output = run_consumer(dependencies, Some(dev_dependencies), &source, "test");
        assert!(
            output.status.success(),
            "facade extension alias={alias}:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let report = String::from_utf8_lossy(&output.stdout);
        for case in [
            "custom_painter_records_a_rectangle",
            "nested_custom_motion_repaints_and_retargets_through_the_facade",
            "custom_render_view_mounts_lays_out_and_paints",
            "proxy_macros_forward_live_and_dry_layout",
            "custom_render_object_shapes_and_paints_text_through_the_facade",
            "custom_painter_draws_text_through_the_facade",
            "gesture_recognizer_uses_headless_virtual_time",
            "pointer_input_schedules_a_widget_rebuild",
            "typed_drag_down_callback_is_available_from_the_widget_surface",
            "downstream_custom_recognizer_competes_in_the_arena",
            "lifecycle_capabilities_are_named_and_run_through_the_facade",
            "interaction_callback_vocabulary_is_nameable_through_the_facade",
            "retained_focus_node_uses_context_capabilities_through_the_facade",
            "presentation_lifecycle_subscription_runs_through_the_facade",
            "semantics_vocabulary_is_named_through_the_facade",
        ] {
            assert!(
                report.contains(&format!("{case} ... ok")),
                "{alias}: missing executed acceptance case {case}:\n{report}"
            );
        }
    }
}

#[test]
fn owner_local_values_fit_every_flip_position() {
    let Some(root) = checkout_root() else { return };
    let source = include_str!("fixtures/owner_local_values.rs");
    for (alias, package, path) in [
        ("flui", "flui", root.to_path_buf()),
        ("flui_sdk", "flui-sdk", root.join("crates/flui-sdk")),
    ] {
        let mut dependencies = toml::Table::new();
        dependencies.insert(alias.into(), dependency(package, &path, false));
        let output = run_consumer(dependencies, None, &rename_facade(source, alias), "test");
        assert!(
            output.status.success(),
            "owner-local values through {package}:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(
            report.contains("owner_local_values_fit_every_flip_position ... ok"),
            "{package}: the consumer's row did not run:\n{report}"
        );
    }
}

/// The handles meant to cross a thread stay `Send` through the facade. Only
/// `flui` reaches the application handle and the host executors, so the
/// consumer depends on `flui` alone.
#[test]
fn cross_thread_handles_stay_sendable() {
    let Some(root) = checkout_root() else { return };
    let mut dependencies = toml::Table::new();
    dependencies.insert("flui".into(), dependency("flui", root, false));
    let output = run_consumer(
        dependencies,
        None,
        include_str!("fixtures/cross_thread_handles.rs"),
        "test",
    );
    assert!(
        output.status.success(),
        "cross-thread handles through flui:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        report.contains("cross_thread_handles_stay_sendable ... ok"),
        "the consumer's row did not run:\n{report}"
    );
}

/// An unannotated closure handed to each family of event setter writes a
/// signal through the `ctx` the framework passes (ADR-0086 §6), through the
/// facade with both catalogs.
#[test]
fn event_setters_infer_cx_through_the_facade() {
    let Some(root) = checkout_root() else { return };
    let mut dependencies = toml::Table::new();
    dependencies.insert(
        "flui".into(),
        facade_with_features(root, &["material", "cupertino"]),
    );
    let output = run_consumer(
        dependencies,
        None,
        include_str!("fixtures/event_setters.rs"),
        "test",
    );
    assert!(
        output.status.success(),
        "event setters through flui:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        report.contains("event_setters_infer_cx_through_the_facade ... ok"),
        "the consumer's row did not run:\n{report}"
    );
}

/// The acceptance application, `tests/fixtures/acceptance_app/`, runs its rows
/// as a crate that depends on the facade alone, with `material` and `serde`
/// (a session records the data revision it was taken against) for the
/// application and `testing` for its rows. Every `#[test]` in the directory
/// must report `... ok`, so a row added there is required here without a
/// second list.
#[test]
fn acceptance_app_runs_through_the_facade() {
    let Some(root) = checkout_root() else { return };
    let table = |features: &[&str]| {
        let mut table = toml::Table::new();
        table.insert("flui".into(), facade_with_features(root, features));
        table
    };
    // The application encodes its documents with the consumer's own codec.
    let mut dependencies = table(&["material", "serde"]);
    let mut serde = toml::Table::new();
    serde.insert(
        String::from("version"),
        toml::Value::String(String::from("1")),
    );
    serde.insert(
        String::from("features"),
        toml::Value::Array(vec![toml::Value::String(String::from("derive"))]),
    );
    dependencies.insert(String::from("serde"), toml::Value::Table(serde));
    dependencies.insert(
        String::from("serde_json"),
        toml::Value::String(String::from("1")),
    );
    let project = consumer_project(
        dependencies,
        Some(table(&["material", "serde", "testing"])),
        "",
    );
    let fixture = root.join("tests/fixtures/acceptance_app");
    copy_tree(&fixture, &project.path().join("src"));
    let rows = test_names(&fixture);
    assert!(rows.len() > 1, "no acceptance rows found in {fixture:?}");

    let output = run_project(&project, "test");
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "acceptance application:\n{report}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for row in rows {
        assert!(
            report.contains(&format!("{row} ... ok")),
            "missing executed acceptance row {row}:\n{report}"
        );
    }
}

/// Copy every file under `from` to the same place under `to`.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create a consumer source directory");
    for entry in std::fs::read_dir(from).expect("read a fixture directory") {
        let entry = entry.expect("fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("fixture entry type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy a fixture file");
        }
    }
}

/// The name of each `#[test]` function in the `.rs` files under `directory`:
/// the `fn` that follows a `#[test]` line, past other attributes.
fn test_names(directory: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(directory).expect("read a fixture directory") {
        let path = entry.expect("fixture entry").path();
        if path.is_dir() {
            names.extend(test_names(&path));
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("read a fixture source");
        let mut after_test = false;
        for line in source.lines().map(str::trim) {
            if line == "#[test]" {
                after_test = true;
            } else if after_test && let Some(signature) = line.strip_prefix("fn ") {
                let name = signature
                    .split(['(', '<'])
                    .next()
                    .expect("BUG: split yields at least one piece");
                names.push(name.to_owned());
                after_test = false;
            }
        }
    }
    names
}

/// `source` as a consumer that names the facade `alias` writes it.
///
/// Rewrites each `flui::` that starts a path: one not preceded by an
/// identifier character or `:`, so `my_flui::x` and `a::flui::x` are left
/// alone. A comment or string literal naming `flui::` would be rewritten
/// too; the fixtures name the facade only in code.
fn rename_facade(source: &str, alias: &str) -> String {
    let mut renamed = String::with_capacity(source.len());
    let mut copied = 0;
    for (at, _) in source.match_indices("flui::") {
        let starts_path = !source[..at]
            .chars()
            .next_back()
            .is_some_and(|before| before.is_alphanumeric() || before == '_' || before == ':');
        if starts_path {
            renamed.push_str(&source[copied..at]);
            renamed.push_str(alias);
            renamed.push_str("::");
            copied = at + "flui::".len();
        }
    }
    renamed.push_str(&source[copied..]);
    renamed
}

/// An application that adds `flui-hot-reload` beside the facade, as ADR-0311
/// §6 has it: the facade names no reload package. `None` when there is no
/// checkout to depend on — see [`checkout_root`].
fn hot_reload_dependencies() -> Option<toml::Table> {
    let root = checkout_root()?;
    let mut dependencies = toml::Table::new();
    dependencies.insert("flui".into(), facade_with_features(root, &[]));
    let mut package = dependency(
        "flui-hot-reload",
        &root.join("crates/flui-hot-reload"),
        false,
    );
    package
        .as_table_mut()
        .expect("BUG: dependency() builds a table")
        .insert(
            "features".into(),
            toml::Value::Array(vec!["app-plugin".into()]),
        );
    dependencies.insert("flui-hot-reload".into(), package);
    Some(dependencies)
}

const SCENE_PLUGIN_SOURCE: &str = "fn build(_: f64, _: f64) -> flui_hot_reload::Scene { flui_hot_reload::Scene::default() } flui_hot_reload::scene_plugin!(build);";
const APP_PLUGIN_SOURCE: &str =
    "flui_hot_reload::app_plugin!(flui::widgets::Text::new(\"hello\"));";

#[test]
fn plugin_factory_requires_the_canonical_scene() {
    let Some(dependencies) = hot_reload_dependencies() else {
        return;
    };
    let output = compile_consumer(
        dependencies,
        "fn build(_: f64, _: f64) -> u8 { 1 } flui_hot_reload::scene_plugin!(build);",
    );
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "non-Scene factory compiled");
    assert!(diagnostics.contains("E0308"), "{diagnostics}");
}

fn reject_safe_teardown(source: &str, function: &str) {
    let source = format!(
        "{source}\npub fn invalid_safe_call() {{ {function}(std::ptr::dangling_mut::<u8>().cast()); }}"
    );
    let Some(dependencies) = hot_reload_dependencies() else {
        return;
    };
    let output = compile_consumer(dependencies, &source);
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "{function} accepted a raw pointer in safe code"
    );
    assert!(
        diagnostics.contains("E0133") && diagnostics.contains(function),
        "{diagnostics}"
    );
}

#[test]
fn plugin_teardown_requires_unsafe() {
    for (source, function) in [
        (SCENE_PLUGIN_SOURCE, "flui_scene_drop"),
        (APP_PLUGIN_SOURCE, "flui_app_drop"),
    ] {
        reject_safe_teardown(source, function);
    }
}
