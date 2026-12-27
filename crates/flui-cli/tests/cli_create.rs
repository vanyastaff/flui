//! Integration tests for `flui create` command.
//!
//! Tests project creation with TempDir, verifying directory structure,
//! template selection, and `--local` flag behavior.

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Get a command for the `flui` binary.
fn flui() -> Command {
    let mut command = cargo_bin_cmd!("flui");
    command.current_dir(repo_root());
    command
}

/// Workspace root — this crate lives at `<root>/crates/flui-cli`.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("BUG: flui-cli must sit two levels below the workspace root")
        .canonicalize()
        .expect("canonical workspace root")
}

/// The workspace's target directory as Cargo itself resolves it —
/// `CARGO_TARGET_DIR`, a configured `build.target-dir`, or `<root>/target` —
/// so the template checks' separate cache (a subdirectory of it, never the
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

/// A nested Cargo command that builds in a shared cache: its target directory,
/// and Cargo's build directory inside it. A user-wide `build.build-dir` with
/// `{workspace-path-hash}` would otherwise put each temporary project's
/// intermediates under that project's own path hash, compiled cold on every
/// run and never removed.
trait InSharedCache {
    fn in_shared_cache(&mut self, cache: &Path) -> &mut Self;
}

impl InSharedCache for std::process::Command {
    fn in_shared_cache(&mut self, cache: &Path) -> &mut Self {
        self.arg("--target-dir")
            .arg(cache)
            .env("CARGO_BUILD_BUILD_DIR", cache.join("build"))
    }
}

/// The environment a nested build gets names a build directory inside its
/// cache, whatever build directory the user's configuration names.
#[test]
fn a_nested_build_keeps_its_intermediates_in_the_shared_cache() {
    let cache = Path::new("/cache/cli-template-check");
    let mut command = std::process::Command::new("cargo");
    command.arg("check").in_shared_cache(cache);
    let build_dir = command
        .get_envs()
        .find(|(name, _)| *name == "CARGO_BUILD_BUILD_DIR")
        .and_then(|(_, value)| value);
    assert_eq!(build_dir, Some(cache.join("build").as_os_str()));
    let args: Vec<&std::ffi::OsStr> = command.get_args().collect();
    assert_eq!(
        args,
        [
            std::ffi::OsStr::new("check"),
            std::ffi::OsStr::new("--target-dir"),
            cache.as_os_str()
        ]
    );
}

/// Generate a project with `--local` and prove it actually compiles.
///
/// This is the real gate on the templates: the file-existence tests below pass
/// just as happily on a template that emits a long-deleted API. Anything that
/// drifts the generated `main.rs` or `Cargo.toml` off the current public
/// surface fails here.
///
/// The check gets its own `--target-dir`: reusing the workspace's would
/// deadlock, since the outer `cargo test` holds that directory's build lock for
/// the duration of the run.
fn assert_generated_project_compiles(template: &str) {
    let root = repo_root();
    let target = workspace_target_dir(&root);
    let name = format!("flui-tmpl-check-{template}");
    let output_dir = TempDir::new().expect("external output directory");
    let project = output_dir.path().join(&name);

    // The explicit check below is the compile oracle; skip the CLI's advisory
    // check so it cannot resolve a fresh graph or build into a private target.
    flui()
        .current_dir(&root)
        .env("CARGO_NET_OFFLINE", "true")
        .args([
            "create",
            &name,
            "--template",
            template,
            "--org",
            "com.test",
            "--local",
            "--no-check",
        ])
        .arg("--path")
        .arg(output_dir.path())
        .assert()
        .success();

    if template == "counter" {
        // What keeps a console from opening beside a release's window on Windows.
        let entry = std::fs::read_to_string(project.join("src/main.rs")).expect("generated entry");
        assert!(
            entry.starts_with(
                "#![cfg_attr(not(debug_assertions), windows_subsystem = \"windows\")]\n"
            ),
            "{entry}"
        );
        // The app and its tests live in the library; main.rs only mounts it.
        let source = std::fs::read_to_string(project.join("src/lib.rs")).expect("generated source");
        for test in GENERATED_COUNTER_TESTS {
            let function = test
                .rsplit("::")
                .next()
                .expect("BUG: a test name always has a trailing segment");
            assert!(
                source.contains(&format!("fn {function}")),
                "the generated counter must ship `{function}`, its `{test}` regression test"
            );
        }
        let manifest: toml::Table = std::fs::read_to_string(project.join("Cargo.toml"))
            .expect("manifest")
            .parse()
            .expect("valid TOML");
        assert_eq!(
            manifest["dev-dependencies"]["flui"]["path"],
            manifest["dependencies"]["flui"]["path"]
        );
        assert_eq!(
            manifest["dev-dependencies"]["flui"]["features"]
                .as_array()
                .expect("features"),
            &[toml::Value::String("testing".into())]
        );
    }

    // An application names the WebGL2 fallback, so it draws in a browser
    // without WebGPU, and its manifest says what removing it saves; a library
    // leaves the choice to the application that links it (ADR-0404).
    {
        let flui_features = |manifest: &toml::Table| -> Vec<String> {
            manifest["dependencies"]["flui"]
                .get("features")
                .and_then(toml::Value::as_array)
                .map_or_default(|features| {
                    features
                        .iter()
                        .filter_map(toml::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
        };
        let text = std::fs::read_to_string(project.join("Cargo.toml"))
            .expect("the application's manifest");
        let manifest: toml::Table = text.parse().expect("valid TOML");
        let features = flui_features(&manifest);
        if template == "widget" {
            assert_eq!(
                features,
                Vec::<&str>::new(),
                "a library names no web fallback"
            );
        } else {
            assert_eq!(
                features,
                ["webgl2"],
                "`--template {template}` keeps the WebGL2 fallback"
            );
            assert!(
                text.contains("WebGPU only"),
                "`--template {template}` says what removing `webgl2` does:\n{text}"
            );
        }
    }

    // Reuse this checkout's resolved dependency graph and cached crates. The
    // generated package is added to the copied lock by Cargo; --offline prevents
    // this test from depending on registry availability or fresh releases.
    std::fs::copy(root.join("Cargo.lock"), project.join("Cargo.lock"))
        .expect("seed the generated project with the workspace's resolved versions");

    // `#[flui::main]` carries what the manifest declares the application
    // opens into the run: the basic project declares links, its own and a
    // feature's, so the attribute's expansion of them compiles with the
    // feature off and on.
    let declares_links = template == "basic";
    if declares_links {
        let manifest = project.join("Cargo.toml");
        let mut text = std::fs::read_to_string(&manifest).expect("generated manifest");
        text.push_str(
            "\n[features]\nlinks = []\n\n\
             [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"tmpl-check\"]\n\
             associated-domains = [\"tmpl-check.example.com\"]\n\n\
             [package.metadata.flui.declares.features.links]\nurl-schemes = [\"tmpl-check-links\"]\n",
        );
        std::fs::write(&manifest, text).expect("the manifest with its links");
    }

    // Template checks share a separate target so the enclosing cargo test's
    // build lock cannot deadlock them. External output paths exercise the same
    // dependency resolution users get outside the framework checkout.
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = std::process::Command::new(&cargo)
        .arg("check")
        .arg("--offline")
        .in_shared_cache(&target.join("cli-template-check"))
        .current_dir(&project)
        .output()
        .expect("run cargo check on the generated project");

    assert!(
        output.status.success(),
        "`flui create --template {template}` generated a project that does not compile:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    if declares_links {
        let output = std::process::Command::new(&cargo)
            .args(["check", "--offline", "--features", "links"])
            .in_shared_cache(&target.join("cli-template-check"))
            .current_dir(&project)
            .output()
            .expect("run cargo check with the links feature");
        assert!(
            output.status.success(),
            "the entry of a project whose feature declares links does not compile:\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
    }
    // A template names exactly the packages and features its source uses
    // (ADR-0088 §6). None uses a design system today, so none may pull one in
    // -- through a facade default included -- nor test support.
    {
        let output = std::process::Command::new(&cargo)
            .args([
                "tree",
                "--offline",
                "--edges",
                "normal,build",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ])
            .current_dir(&project)
            .output()
            .expect("normal dependency graph");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let graph = String::from_utf8_lossy(&output.stdout);
        for unused in ["flui-testing ", "flui-material ", "flui-cupertino "] {
            assert!(
                !graph.lines().any(|line| line.starts_with(unused)),
                "`flui create --template {template}` must not depend on `{}`, \
                 which its source does not use:\n{graph}",
                unused.trim_end()
            );
        }
    }
    if template == "counter" {
        run_generated_counter_tests(&cargo, &project, &target);
    }
}

/// Every test the generated counter is contracted to ship, by name.
///
/// The whole binary runs and each name must appear as passed, so a test that
/// exists in the template but is not listed here cannot hide: the run's own
/// `test result` line is asserted against this list's length. That count is why
/// the list has to be extended whenever the template gains a test — and why a
/// generated test that silently never executed, which is how a layout
/// regression once passed this harness, now fails it. A scenario `scenarios!`
/// lists is a `#[test]` of the module `headless` the macro writes beside it.
const GENERATED_COUNTER_TESTS: &[&str] = &[
    "tests::headless::counter_increments",
    "tests::each_app_owns_its_state",
    "tests::headless::counter_content_is_centred",
];

/// Run the generated counter's own test binary and require every test in it.
///
/// The binary runs whole — no `--exact`, no test-name filter — so the harness
/// cannot pin itself to a subset of the template's tests and report a pass for
/// the rest.
fn run_generated_counter_tests(cargo: &str, project: &Path, target: &Path) {
    // The tests live in the library (so does the app; main.rs only mounts
    // it), and `--lib` is exactly that one target.
    let output = std::process::Command::new(cargo)
        .args(["test", "--offline", "--lib"])
        .in_shared_cache(&target.join("cli-template-check"))
        .args(["--", "--nocapture"])
        .current_dir(project)
        .output()
        .expect("generated counter regression suite");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for test in GENERATED_COUNTER_TESTS {
        assert!(
            stdout.contains(&format!("test {test} ... ok")),
            "generated test `{test}` did not execute and pass: {stdout}"
        );
    }
    // The test binary is the only thing this invocation runs, so its result
    // line is the template's test count. A `#[test]` added to the template
    // without being added to GENERATED_COUNTER_TESTS lands here.
    let expected = format!(
        "test result: ok. {} passed; 0 failed",
        GENERATED_COUNTER_TESTS.len()
    );
    assert!(
        stdout.contains(&expected),
        "the generated counter did not run exactly the {} tests this harness \
         accounts for (`{expected}` absent): {stdout}",
        GENERATED_COUNTER_TESTS.len()
    );
}

#[test]
fn generated_basic_project_compiles() {
    assert_generated_project_compiles("basic");
}

#[test]
fn generated_counter_project_compiles() {
    assert_generated_project_compiles("counter");
}

#[test]
fn generated_empty_project_compiles() {
    assert_generated_project_compiles("empty");
}

#[test]
fn generated_widget_project_compiles() {
    assert_generated_project_compiles("widget");
}

/// The widget template ships a widget test (`greeting_renders_its_name`); a
/// bare `cargo check` would let that test rot silently — compiled once,
/// never executed. This runs the generated library's own test binary and
/// requires that test to actually execute and pass, the same way
/// `run_generated_counter_tests` does for the counter template.
#[test]
fn generated_widget_project_test_passes() {
    let root = repo_root();
    let target = workspace_target_dir(&root);
    let name = "flui-tmpl-check-widget-test";
    let output_dir = TempDir::new().expect("external output directory");
    let project = output_dir.path().join(name);

    flui()
        .current_dir(&root)
        .env("CARGO_NET_OFFLINE", "true")
        .args([
            "create",
            name,
            "--template",
            "widget",
            "--org",
            "com.test",
            "--local",
            "--no-check",
        ])
        .arg("--path")
        .arg(output_dir.path())
        .assert()
        .success();

    assert!(
        !project.join("src/main.rs").exists(),
        "a widget template must not ship a main.rs"
    );

    std::fs::copy(root.join("Cargo.lock"), project.join("Cargo.lock"))
        .expect("seed the generated project with the workspace's resolved versions");

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = std::process::Command::new(&cargo)
        .args(["test", "--offline"])
        .in_shared_cache(&target.join("cli-template-check"))
        .args(["--", "--nocapture"])
        .current_dir(&project)
        .output()
        .expect("run the generated widget's test binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("test tests::greeting_renders_its_name ... ok"),
        "the generated widget's own test did not execute and pass: {stdout}"
    );
}

#[test]
fn create_project_default_template_is_counter() {
    let tmp = TempDir::new().expect("temp dir");
    let project_dir = tmp.path().join("test-default");

    flui()
        .args(["create", "test-default", "--org", "com.test", "--no-check"])
        .arg("--path")
        .arg(tmp.path())
        .assert()
        .success();

    // Default template is counter — src/main.rs should exist
    assert!(project_dir.join("src").join("main.rs").exists());
}

/// Every project `flui create` writes carries its agent guide and skills; only an application,
/// which `flui run --agent` serves, registers the `flui` MCP server.
#[test]
fn every_project_carries_its_agent_files() {
    let tmp = TempDir::new().expect("temp dir");
    for (name, flags, application) in [
        ("app", &["--template", "counter"][..], true),
        ("views", &["--lib"][..], false),
    ] {
        flui()
            .args(["create", name, "--org", "com.test", "--no-check"])
            .args(flags)
            .arg("--path")
            .arg(tmp.path())
            .assert()
            .success();
        let project = tmp.path().join(name);
        assert!(project.join("AGENTS.md").is_file(), "{name}: AGENTS.md");
        assert_eq!(
            std::fs::read_to_string(project.join("CLAUDE.md")).expect("CLAUDE.md"),
            "@AGENTS.md\n",
            "{name}"
        );
        let skills = project.join(".agents").join("skills");
        assert!(
            std::fs::read_dir(&skills)
                .unwrap_or_else(|error| panic!("{name}: {}: {error}", skills.display()))
                .filter_map(Result::ok)
                .any(|entry| entry.path().join("SKILL.md").is_file()),
            "{name}: a skill under .agents/skills"
        );
        assert_eq!(
            project.join(".mcp.json").is_file(),
            application,
            "{name}: .mcp.json"
        );
    }
}
#[test]
fn every_project_gives_rust_analyzer_a_target_directory_of_its_own() {
    let tmp = TempDir::new().expect("temp dir");
    for (name, flags) in [
        ("counter", &["--template", "counter"][..]),
        ("empty", &["--template", "empty"][..]),
        ("widgets", &["--lib"][..]),
    ] {
        flui()
            .args(["create", name, "--org", "com.test", "--no-check"])
            .args(flags)
            .arg("--path")
            .arg(tmp.path())
            .assert()
            .success();
        let project = tmp.path().join(name);
        let config: toml::Table = std::fs::read_to_string(project.join("rust-analyzer.toml"))
            .unwrap_or_else(|error| panic!("{name}: rust-analyzer.toml: {error}"))
            .parse()
            .unwrap_or_else(|error| panic!("{name}: rust-analyzer.toml is not TOML: {error}"));
        // `true` is rust-analyzer's own subdirectory of the target directory,
        // `target/rust-analyzer`, which the project's `/target` rule ignores.
        assert_eq!(
            config.get("cargo").and_then(|cargo| cargo.get("targetDir")),
            Some(&toml::Value::Boolean(true)),
            "{name}: {config:?}"
        );
    }
}

#[test]
fn templates_depend_on_the_facade_alone() {
    let tmp = TempDir::new().expect("temp dir");
    for template in ["basic", "counter"] {
        flui()
            .args([
                "create",
                template,
                "--template",
                template,
                "--local",
                "--no-check",
                "--path",
            ])
            .arg(tmp.path())
            .assert()
            .success();
        let path = tmp.path().join(template).join("Cargo.toml");
        let manifest: toml::Table = std::fs::read_to_string(path)
            .expect("manifest")
            .parse()
            .expect("TOML");
        let dependencies = manifest["dependencies"].as_table().expect("dependencies");
        assert_eq!(
            dependency_identities(dependencies),
            ["flui"],
            "dependency packages for {template}"
        );
        let facade = &dependencies["flui"];
        assert_eq!(
            Path::new(facade["path"].as_str().expect("facade source")),
            repo_root()
        );
        // An application names the web's WebGL2 fallback alone (ADR-0404);
        // the facade names no reload package (ADR-0311 §6).
        assert_eq!(
            facade.get("features").and_then(toml::Value::as_array),
            Some(&vec![toml::Value::String("webgl2".into())]),
            "facade features for {template}: {facade}"
        );
    }
}

fn dependency_identities(dependencies: &toml::Table) -> Vec<&str> {
    let mut packages: Vec<_> = dependencies
        .iter()
        .map(|(name, value)| {
            value
                .as_table()
                .and_then(|table| table.get("package"))
                .map_or(name.as_str(), |package| {
                    package.as_str().expect("Cargo package name")
                })
        })
        .collect();
    packages.sort_unstable();
    packages
}

#[test]
fn dry_run_writes_nothing_and_lists_key_files() {
    let tmp = TempDir::new().expect("temp dir");
    let project_dir = tmp.path().join("dry-app");

    flui()
        .args([
            "create",
            "dry-app",
            "--org",
            "com.test",
            "--template",
            "basic",
            "--dry-run",
        ])
        .arg("--path")
        .arg(tmp.path())
        .assert()
        .success()
        .stderr(predicate::str::contains("Cargo.toml"))
        .stderr(
            predicate::str::contains("src/main.rs").or(predicate::str::contains("src\\main.rs")),
        );

    assert!(
        !project_dir.exists(),
        "--dry-run must not create the project directory"
    );
}

/// A name of a directory need not be Unicode, and JSON holds nothing else.
#[cfg(target_os = "linux")]
#[test]
fn an_event_names_a_path_of_any_name() {
    use std::os::unix::ffi::OsStrExt as _;

    let told = flui()
        .args([
            "create",
            "app",
            "--template",
            "empty",
            "--dry-run",
            "--json",
        ])
        .arg("--path")
        .arg(std::ffi::OsStr::from_bytes(b"apps\xe9"))
        .assert()
        .success();
    let told = String::from_utf8(told.get_output().stdout.clone()).expect("events are text");
    let paths: Vec<String> = told
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("an event"))
        .filter(|event| event["event"] != "create.file")
        .filter_map(|event| event["path"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(paths, ["apps\u{fffd}/app"; 2], "{told}");
}

#[test]
fn json_create_stdout_is_pure_ndjson_ending_in_create_done() {
    let tmp = TempDir::new().expect("temp dir");

    let output = flui()
        .args([
            "create",
            "json-app",
            "--org",
            "com.test",
            "--no-check",
            "--json",
        ])
        .arg("--path")
        .arg(tmp.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let stdout = String::from_utf8(output).expect("utf8 stdout");

    let events: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|e| panic!("not NDJSON: {line}: {e}"))
        })
        .collect();
    assert!(!events.is_empty(), "no JSON events emitted");
    assert_eq!(
        events.last().expect("at least one event")["event"],
        "create.done",
        "stdout must end in create.done: {stdout}"
    );
    assert_eq!(
        events.first().expect("at least one event")["event"],
        "create.start"
    );
}

/// An application project names its identifier (organization plus name, the
/// Android package form) in `.cargo/config.toml`, so every cargo invocation in
/// it builds the application with it; a widget library has no application.
#[test]
fn created_application_builds_with_its_identifier() {
    let tmp = TempDir::new().expect("temp dir");
    for (name, args, expected) in [
        (
            "id-app",
            &["--template", "basic"][..],
            Some("com.test.id_app"),
        ),
        ("id-widget", &["--template", "widget"][..], None),
    ] {
        flui()
            .args(["create", name, "--org", "com.test", "--no-check"])
            .args(args)
            .arg("--path")
            .arg(tmp.path())
            .assert()
            .success();
        let config = tmp.path().join(name).join(".cargo").join("config.toml");
        let declared = std::fs::read_to_string(&config).ok().map(|text| {
            let table: toml::Table = toml::from_str(&text).expect("valid TOML");
            table["env"]["FLUI_APP_ID"]
                .as_str()
                .expect("FLUI_APP_ID is a string")
                .to_owned()
        });
        assert_eq!(declared.as_deref(), expected, "{name}");
    }
}

/// Every application template's workspace root optimizes its dependencies in
/// a debug build, as this workspace does: without it wgpu, naga, Parley and
/// lyon set the frame time of a new project's first `flui run`. Its release
/// build links with whole-program LTO, sizes the dependencies and keeps the
/// frame crates at full speed, strips symbols, and `--profile profiling` keeps
/// them.
#[test]
fn every_application_template_optimizes_its_dependencies_in_debug() {
    let tmp = TempDir::new().expect("temp dir");
    for name in ["counter", "basic", "empty"] {
        flui()
            .args(["create", name, "--template", name, "--no-check", "--path"])
            .arg(tmp.path())
            .assert()
            .success();
        let manifest: toml::Table =
            std::fs::read_to_string(tmp.path().join(name).join("Cargo.toml"))
                .expect("root manifest")
                .parse()
                .expect("TOML");
        let dependencies = &manifest["profile"]["dev"]["package"]["*"];
        assert_eq!(
            dependencies
                .get("opt-level")
                .and_then(toml::Value::as_integer),
            Some(3),
            "{name}: [profile.dev.package.\"*\"] opt-level"
        );
        assert_eq!(
            manifest["profile"]["release"]
                .get("lto")
                .and_then(toml::Value::as_str),
            Some("fat"),
            "{name}: [profile.release] lto"
        );
        let release_packages = &manifest["profile"]["release"]["package"];
        assert_eq!(
            release_packages["*"]
                .get("opt-level")
                .and_then(toml::Value::as_str),
            Some("s"),
            "{name}: [profile.release.package.\"*\"] opt-level"
        );
        for frame_crate in ["flui-view", "flui-rendering", "flui-engine", "flui-runtime"] {
            assert_eq!(
                release_packages
                    .get(frame_crate)
                    .and_then(|package| package.get("opt-level"))
                    .and_then(toml::Value::as_integer),
                Some(3),
                "{name}: [profile.release.package.{frame_crate}] opt-level"
            );
        }
        assert_eq!(
            manifest["profile"]["release"]
                .get("strip")
                .and_then(toml::Value::as_str),
            Some("symbols"),
            "{name}: [profile.release] strip"
        );
        assert_eq!(
            manifest["profile"]["profiling"]
                .get("inherits")
                .and_then(toml::Value::as_str),
            Some("release"),
            "{name}: [profile.profiling] inherits"
        );
    }
}

/// Until the framework is on crates.io, a project created without `--local`
/// depends on the repository at the tag of this CLI's release, or at `main` for a CLI built between
/// releases, whose tag does not exist, in its dependencies and in
/// the testing features of its dev-dependencies.
#[test]
fn a_project_without_a_local_checkout_depends_on_the_repository_at_the_clis_version() {
    let tmp = TempDir::new().expect("temp dir");
    flui()
        .args([
            "create",
            "tagged",
            "--template",
            "widget",
            "--no-check",
            "--path",
        ])
        .arg(tmp.path())
        .assert()
        .success();
    let manifest: toml::Table = std::fs::read_to_string(tmp.path().join("tagged/Cargo.toml"))
        .expect("manifest")
        .parse()
        .expect("TOML");
    let version = flui_protocol::TRAIN_VERSION;
    let (key, reference) = if version.ends_with("-dev") {
        ("branch", "main".to_owned())
    } else {
        ("tag", format!("v{version}"))
    };
    for table in ["dependencies", "dev-dependencies"] {
        let flui = &manifest[table]["flui"];
        assert_eq!(
            flui.get("git").and_then(toml::Value::as_str),
            Some(env!("CARGO_PKG_REPOSITORY")),
            "{table}: {flui}"
        );
        assert_eq!(
            flui.get(key).and_then(toml::Value::as_str),
            Some(reference.as_str()),
            "{table}: {flui}"
        );
    }
}

/// A `--local` path that is not a FLUI checkout is refused with its reason
/// before anything is written, as an error rather than a panic.
#[test]
fn a_local_path_outside_a_flui_checkout_is_refused_before_anything_is_written() {
    let tmp = TempDir::new().expect("temp dir");
    let not_flui = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&not_flui).expect("directory");
    std::fs::write(
        not_flui.join("Cargo.toml"),
        "[package]\nname = \"elsewhere\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    flui()
        .args(["create", "refused", "--no-check"])
        .arg(format!("--local={}", not_flui.display()))
        .arg("--path")
        .arg(tmp.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("is not a FLUI workspace root"));
    assert!(!tmp.path().join("refused").exists());
}

/// A project created under a Rust older than FLUI builds with is told so in one line with its
/// remedy: cargo, which would refuse the framework crate by crate, is not run.
#[cfg(unix)]
#[test]
fn a_rust_older_than_flui_needs_is_named_instead_of_cargos_refusals() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = TempDir::new().expect("temp dir");
    let tools = tmp.path().join("tools");
    std::fs::create_dir_all(&tools).expect("directory");
    for (tool, script) in [
        (
            "rustc",
            "#!/bin/sh\necho 'rustc 1.9.0 (e4e8b6668 2016-05-18)'\n",
        ),
        ("cargo", "#!/bin/sh\necho 'cargo ran' >&2\nexit 101\n"),
    ] {
        let path = tools.join(tool);
        std::fs::write(&path, script).expect("a stand-in");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("its mode");
    }
    let path = std::env::join_paths(std::iter::once(tools).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .expect("a search path");
    flui()
        .args(["create", "outdated", "--template", "empty", "--path"])
        .arg(tmp.path().join("apps"))
        .env("PATH", path)
        .assert()
        .success()
        .stderr(
            predicate::str::contains("rustc 1.9.0 (e4e8b6668 2016-05-18) is older than")
                .and(predicate::str::contains("rustup update"))
                .and(predicate::str::contains(
                    "'outdated', which does not compile yet",
                ))
                .and(predicate::str::contains("cargo ran").not()),
        );
}

/// The next steps name the directory the project is in, wherever `--path` put it, as one word a
/// shell reads.
#[test]
fn the_next_steps_enter_the_directory_the_project_is_in() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let steps = |args: &[&str]| {
        let output = flui()
            .current_dir(tmp.path())
            .args(["create", "demo", "--org", "com.test", "--no-check"])
            .args(["--template", "empty"])
            .args(args)
            .assert()
            .success();
        String::from_utf8_lossy(&output.get_output().stderr).into_owned()
    };
    let apart = std::path::Path::new("my apps").join("demo");
    for (args, enter) in [
        (&[][..], "cd demo".to_owned()),
        (
            &["--path", "my apps"],
            format!("cd \"{}\"", apart.display()),
        ),
    ] {
        let printed = steps(args);
        assert!(printed.contains(&enter), "{enter}: {printed}");
    }
}
