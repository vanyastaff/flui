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
fn assert_generated_project_compiles(template: &str, hot_reload: bool) {
    let root = repo_root();
    let target = workspace_target_dir(&root);
    let name = if hot_reload {
        format!("flui-tmpl-check-{template}-hot-reload")
    } else {
        format!("flui-tmpl-check-{template}")
    };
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
        .args(hot_reload.then_some("--hot-reload"))
        .assert()
        .success();

    if template == "counter" && !hot_reload {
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
        let manifest_path = if hot_reload {
            project.join(format!("{name}-host/Cargo.toml"))
        } else {
            project.join("Cargo.toml")
        };
        let text = std::fs::read_to_string(&manifest_path).expect("the application's manifest");
        let manifest: toml::Table = text.parse().expect("valid TOML");
        let features = flui_features(&manifest);
        if hot_reload {
            for library in ["types", "logic"] {
                let library_manifest: toml::Table =
                    std::fs::read_to_string(project.join(format!("{name}-{library}/Cargo.toml")))
                        .expect("a library member's manifest")
                        .parse()
                        .expect("valid TOML");
                assert_eq!(
                    flui_features(&library_manifest),
                    Vec::<String>::new(),
                    "the `{library}` crate leaves the web fallback to the host"
                );
            }
        }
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
    let declares_links = template == "basic" && !hot_reload;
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
        .arg("--target-dir")
        .arg(target.join("cli-template-check"))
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
            .arg("--target-dir")
            .arg(target.join("cli-template-check"))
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
    if hot_reload {
        assert_reload_only_in_the_reload_build(&cargo, &project, &target, &name);
    }
    if template == "counter" && !hot_reload {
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

/// A hot-reload project's host carries the reload hook only in the build
/// `flui run` makes (`reload_feature`, default features off): its default
/// build, which `flui build --release` and `cargo build --release` make, links
/// the logic crate and enables no `host-hook`, so the loader and the watcher
/// are not reached. The reload build must still compile, and must not link
/// the logic crate the running host would be relinked over.
fn assert_reload_only_in_the_reload_build(cargo: &str, project: &Path, target: &Path, name: &str) {
    let host = format!("{name}-host");
    let logic = format!("{name}-logic");
    let config: toml::Table = std::fs::read_to_string(project.join("flui.toml"))
        .expect("flui.toml")
        .parse()
        .expect("valid TOML");
    let feature = config["hot_reload"]["reload_feature"]
        .as_str()
        .expect("`flui run` is told which host feature reloads");
    let reload_build = [
        "--no-default-features".to_owned(),
        "--features".to_owned(),
        format!("{host}/{feature}"),
    ];
    let feature_graph = |extra: &[String]| -> String {
        let output = std::process::Command::new(cargo)
            .args([
                "tree",
                "--offline",
                "--locked",
                "-p",
                &host,
                "--edges",
                "features",
                "--invert",
                "flui-hot-reload",
            ])
            .args(["--prefix", "none"])
            .args(extra)
            .current_dir(project)
            .output()
            .expect("host feature graph");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    let default = feature_graph(&[]);
    assert!(
        !default.contains("feature \"host-hook\""),
        "the host's default build must not turn on the reload hook:\n{default}"
    );
    assert!(
        default
            .lines()
            .any(|line| line.starts_with(&format!("{logic} "))),
        "the host's default build must link the logic crate:\n{default}"
    );

    let reload = feature_graph(&reload_build);
    assert!(
        reload.contains("feature \"host-hook\""),
        "the reload build must turn on the reload hook:\n{reload}"
    );
    assert!(
        !reload
            .lines()
            .any(|line| line.starts_with(&format!("{logic} "))),
        "the reload build must not link the logic crate:\n{reload}"
    );

    let output = std::process::Command::new(cargo)
        .args(["check", "--offline", "--locked", "-p", &host])
        .args(&reload_build)
        .arg("--target-dir")
        .arg(target.join("cli-template-check"))
        .current_dir(project)
        .output()
        .expect("run cargo check on the reload build");
    assert!(
        output.status.success(),
        "the hot-reload host's reload build does not compile:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );

    // The linked build has no reload hook, so its counter must rebuild through
    // the framework: the logic crate's own test taps it and reads the count.
    let output = std::process::Command::new(cargo)
        .args(["test", "--offline", "--locked", "-p", &logic, "--lib"])
        .arg("--target-dir")
        .arg(target.join("cli-template-check"))
        .current_dir(project)
        .output()
        .expect("run the logic crate's tests");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("tests::a_tap_shows_the_new_count ... ok"),
        "the linked counter must show the new count after a tap:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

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
        .arg("--target-dir")
        .arg(target.join("cli-template-check"))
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
    assert_generated_project_compiles("basic", false);
}

#[test]
fn generated_counter_project_compiles() {
    assert_generated_project_compiles("counter", false);
}

#[test]
fn generated_empty_project_compiles() {
    assert_generated_project_compiles("empty", false);
}

#[test]
fn generated_widget_project_compiles() {
    assert_generated_project_compiles("widget", false);
}

/// The host, worker and types crates `--hot-reload` generates build against
/// the facade and `flui-hot-reload` side by side (ADR-0311 §6).
#[test]
fn generated_hot_reload_project_compiles() {
    assert_generated_project_compiles("counter", true);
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
        .arg("--target-dir")
        .arg(target.join("cli-template-check"))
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

#[test]
fn every_project_gives_rust_analyzer_a_target_directory_of_its_own() {
    let tmp = TempDir::new().expect("temp dir");
    for (name, flags) in [
        ("counter", &["--template", "counter"][..]),
        ("empty", &["--template", "empty"][..]),
        ("widgets", &["--lib"][..]),
        ("reload", &["--hot-reload"][..]),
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
fn templates_depend_on_the_facade_and_hot_reload_on_its_package() {
    let tmp = TempDir::new().expect("temp dir");
    for (name, template, hot_reload) in [
        ("basic", "basic", false),
        ("counter", "counter", false),
        ("reload", "counter", true),
        ("flui-reload", "counter", true),
    ] {
        let mut command = flui();
        command
            .args([
                "create",
                name,
                "--template",
                template,
                "--local",
                "--no-check",
                "--path",
            ])
            .arg(tmp.path());
        if hot_reload {
            command.arg("--hot-reload");
        }
        command.assert().success();
        let members = if hot_reload {
            vec![
                format!("{name}-types"),
                format!("{name}-logic"),
                format!("{name}-host"),
            ]
        } else {
            vec![String::new()]
        };
        for member in members {
            let path = tmp.path().join(name).join(&member).join("Cargo.toml");
            let manifest: toml::Table = std::fs::read_to_string(path)
                .expect("manifest")
                .parse()
                .expect("TOML");
            let dependencies = manifest["dependencies"].as_table().expect("dependencies");
            let types_package = format!("{name}-types");
            let host_package = format!("{name}-host");
            let logic_package = format!("{name}-logic");
            let mut expected = vec!["flui"];
            if hot_reload {
                expected.push("flui-hot-reload");
            }
            if hot_reload && member != types_package {
                expected.push(&types_package);
            }
            if hot_reload && member == host_package {
                expected.push("tracing");
                expected.push(&logic_package);
            }
            expected.sort_unstable();
            assert_eq!(
                dependency_identities(dependencies),
                expected,
                "dependency packages for {name}/{member}"
            );
            let facade = &dependencies["flui"];
            assert_eq!(
                Path::new(facade["path"].as_str().expect("facade source")),
                repo_root()
            );
            // The facade names no reload package (ADR-0311 §6): no member
            // turns a facade feature on for it. The application, the plain
            // project or the reload host, names the web's WebGL2 fallback
            // alone (ADR-0404); the reload libraries name nothing.
            let application = !hot_reload || member == host_package;
            let features = facade
                .get("features")
                .map(|features| features.as_array().expect("a feature list"));
            if application {
                assert_eq!(
                    features,
                    Some(&vec![toml::Value::String("webgl2".into())]),
                    "facade features for {name}/{member}: {facade}"
                );
            } else {
                assert!(
                    features.is_none(),
                    "facade features for {name}/{member}: {facade}"
                );
            }
            if hot_reload && member != types_package {
                assert_eq!(
                    dependencies[&types_package]["path"].as_str(),
                    Some(format!("../{types_package}").as_str())
                );
            }
            if hot_reload {
                let reload = &dependencies["flui-hot-reload"];
                assert_eq!(
                    Path::new(reload["path"].as_str().expect("package source")),
                    repo_root().join("packages/flui-hot-reload")
                );
                let features: Vec<&str> = reload["features"]
                    .as_array()
                    .expect("features")
                    .iter()
                    .map(|feature| feature.as_str().expect("feature name"))
                    .collect();
                // The host turns `host-hook` on only through its `reload`
                // feature, so its default build carries no reload hook.
                assert_eq!(
                    features,
                    ["app-plugin"],
                    "flui-hot-reload features for {name}/{member}"
                );
            }
            if hot_reload && member == host_package {
                assert_eq!(
                    dependencies[&logic_package]["optional"].as_bool(),
                    Some(true),
                    "the host links the logic crate only through `linked`"
                );
                let features = manifest["features"].as_table().expect("host features");
                let names = |feature: &str| -> Vec<&str> {
                    features[feature]
                        .as_array()
                        .expect("feature list")
                        .iter()
                        .map(|name| name.as_str().expect("feature name"))
                        .collect()
                };
                assert_eq!(names("default"), ["linked"]);
                assert_eq!(names("linked"), [format!("dep:{logic_package}")]);
                assert_eq!(names("reload"), ["flui-hot-reload/host-hook"]);
            }
        }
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
        (
            "id-reload",
            &["--hot-reload"][..],
            Some("com.test.id_reload"),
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
    for (name, template, hot_reload) in [
        ("counter", "counter", false),
        ("basic", "basic", false),
        ("empty", "empty", false),
        ("reload", "counter", true),
    ] {
        let mut command = flui();
        command
            .args([
                "create",
                name,
                "--template",
                template,
                "--no-check",
                "--path",
            ])
            .arg(tmp.path());
        if hot_reload {
            command.arg("--hot-reload");
        }
        command.assert().success();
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
