//! Integration tests for `flui build`.

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Get a command for the `flui` binary.
fn flui() -> Command {
    cargo_bin_cmd!("flui")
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

/// Parse a captured stdout stream as NDJSON: one `serde_json::Value` per
/// non-empty line, panicking (with the offending line) on any line that
/// is not valid JSON — a `--json` run must never interleave plain text.
fn ndjson_events(stdout: &[u8]) -> Vec<serde_json::Value> {
    let text = String::from_utf8(stdout.to_vec()).expect("stdout is UTF-8");
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|e| panic!("not one JSON object per line ({e}): {line:?}"))
        })
        .collect()
}

#[test]
fn desktop_build_outside_a_project_in_json_mode_emits_a_pure_error_event() {
    let tmp = TempDir::new().expect("empty temp dir");

    let output = flui()
        .current_dir(tmp.path())
        .args(["build", "desktop", "--json"])
        .output()
        .expect("run flui build desktop --json");

    assert!(!output.status.success());
    assert_eq!(output.status.code(), Some(6));

    // The stdout stream is pure NDJSON: every line parses, and the error
    // event carries the exit code and a message naming the missing file.
    let events = ndjson_events(&output.stdout);
    let error_event = events
        .iter()
        .find(|event| event["event"] == "error")
        .unwrap_or_else(|| panic!("no `error` event in {events:?}"));
    assert_eq!(error_event["code"], 6);
    assert!(
        error_event["message"]
            .as_str()
            .expect("message is a string")
            .contains("Cargo.toml not found")
    );
}

/// Real end-to-end build: scaffolds a project against this checkout and
/// builds it for desktop, gated behind `FLUI_CLI_LIVE_BUILD=1` because it
/// runs a genuine `cargo build` (slow, and needs a working toolchain).
#[test]
fn live_desktop_build_produces_an_artifact_on_disk() {
    if std::env::var_os("FLUI_CLI_LIVE_BUILD").is_none() {
        eprintln!(
            "skipping live_desktop_build_produces_an_artifact_on_disk: set FLUI_CLI_LIVE_BUILD=1 to run a real `flui build desktop`"
        );
        return;
    }

    let repo_root = repo_root();
    let workdir = TempDir::new().expect("scaffold workdir");
    let name = "flui-live-build-check";
    let project = workdir.path().join(name);

    flui()
        .current_dir(&repo_root)
        .env("CARGO_NET_OFFLINE", "true")
        .args([
            "create",
            name,
            "--org",
            "com.test",
            "--template",
            "empty",
            "--no-check",
        ])
        .arg(format!("--local={}", repo_root.display()))
        .arg("--path")
        .arg(workdir.path())
        .assert()
        .success();

    // Seed the resolved versions so the build does not need network access.
    std::fs::copy(repo_root.join("Cargo.lock"), project.join("Cargo.lock"))
        .expect("seed generated project with the workspace's resolved versions");

    let output = flui()
        .current_dir(&project)
        .env("CARGO_NET_OFFLINE", "true")
        .args(["build", "desktop", "--json"])
        .output()
        .expect("run flui build desktop --json");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let events = ndjson_events(&output.stdout);
    let done = events
        .iter()
        .find(|event| event["event"] == "build.done")
        .unwrap_or_else(|| panic!("no `build.done` event in {events:?}"));
    assert_eq!(done["ok"], true);
    let artifacts = done["artifacts"].as_array().expect("artifacts array");
    assert_eq!(
        artifacts.len(),
        1,
        "expected exactly one artifact: {artifacts:?}"
    );
    let kind = artifacts[0]["kind"].as_str().expect("artifact kind");
    assert!(
        matches!(kind, "binary" | "app-bundle"),
        "unexpected desktop artifact kind: {kind}"
    );
    let path = artifacts[0]["path"].as_str().expect("artifact path");
    assert!(
        Path::new(path).exists(),
        "reported artifact path does not exist: {path}"
    );
}

fn web_selector_reaches_cargo(selector: &str, selected: &str, release: bool) {
    let fixture = TempDir::new().expect("web selector fixture");
    let root = fixture.path();
    std::fs::create_dir_all(root.join("src")).expect("source directory");
    std::fs::create_dir_all(root.join("examples")).expect("example directory");
    std::fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = [\"members/selected\"]\nresolver = \"3\"\n[package]\nname = \"default-web-app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n").expect("manifest");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("main");
    std::fs::write(root.join("examples/selected-demo.rs"), "fn main() {}\n").expect("example");
    let member = root.join("members/selected");
    std::fs::create_dir_all(member.join("src")).expect("selected package directory");
    std::fs::write(
        member.join("Cargo.toml"),
        "[package]\nname = \"selected-web-app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\nflui = { path = \"../../facade\" }\n",
    )
    .expect("selected package manifest");
    std::fs::write(member.join("src/main.rs"), "fn main() {}\n").expect("selected package main");
    // The selected package names the facade, under whose key a release
    // build turns the ceiling on (ADR-0398 §2).
    let facade = root.join("facade");
    std::fs::create_dir_all(facade.join("src")).expect("facade directory");
    std::fs::write(
        facade.join("Cargo.toml"),
        "[package]\nname = \"flui\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\nrelease-max-level-info = []\n",
    )
    .expect("facade manifest");
    std::fs::write(facade.join("src/lib.rs"), "").expect("facade library");
    let tools = root.join("tools");
    std::fs::create_dir(&tools).expect("tool directory");
    // Metadata and target selection remain real Cargo operations. Only native
    // SDK discovery and compilation are replaced: refusal exposes the exact
    // selected build command without requiring an installed wasm toolchain.
    let source = tools.join("tool.rs");
    std::fs::write(
        &source,
        r#"
use std::{env, path::Path, process::{Command, exit}};
fn main() {
    let exe = env::current_exe().expect("tool executable");
    let name = Path::new(&exe).file_stem().expect("tool name").to_string_lossy();
    let args: Vec<_> = env::args_os().skip(1).collect();
    match name.as_ref() {
        "rustc" if args.iter().any(|arg| arg == "target-libdir") => {
            let target = args.iter().skip_while(|arg| *arg != "--target").nth(1).expect("a target");
            let libraries = Path::new(&env::var_os("FLUI_FIXTURE_TARGET_LIBS").expect("target libraries")).join(target);
            println!("{}", libraries.display());
        }
        "rustc" => {
            let status = Command::new(env::var_os("FLUI_FIXTURE_REAL_RUSTC").expect("real rustc"))
                .args(args).status().expect("rustc");
            exit(status.code().unwrap_or(1));
        }
        "wasm-bindgen" => println!("wasm-bindgen 0.2.100"),
        "cargo" if args.first().is_some_and(|arg| arg == "build") => {
            eprintln!("selected fixture Cargo args: {args:?}");
            exit(31);
        }
        "cargo" => {
            let status = Command::new(env::var_os("FLUI_FIXTURE_REAL_CARGO").expect("real Cargo"))
                .args(args).status().expect("Cargo metadata");
            exit(status.code().unwrap_or(1));
        }
        _ => panic!("unknown fixture tool"),
    }
}
"#,
    )
    .expect("tool source");
    let shim = tools.join(format!("fixture-tool{}", std::env::consts::EXE_SUFFIX));
    let output = std::process::Command::new("rustc")
        .args(["--edition", "2024"])
        .arg(&source)
        .arg("-o")
        .arg(&shim)
        .output()
        .expect("compile fixture tool");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for name in ["rustc", "wasm-bindgen", "cargo"] {
        std::fs::copy(
            &shim,
            tools.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        )
        .expect("install tool alias");
    }
    // The toolchain the build asks has the wasm target's libraries.
    let target_libs = root.join("target-libs");
    std::fs::create_dir_all(target_libs.join("wasm32-unknown-unknown")).expect("wasm libraries");
    let real_cargo = which::which("cargo").expect("real Cargo executable");
    let real_rustc = which::which("rustc").expect("real rustc executable");
    let mut paths = vec![tools];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let output = flui()
        .timeout(std::time::Duration::from_secs(30))
        .current_dir(root)
        .env("PATH", std::env::join_paths(paths).expect("fixture PATH"))
        .env("FLUI_FIXTURE_REAL_CARGO", real_cargo)
        .env("FLUI_FIXTURE_REAL_RUSTC", real_rustc)
        .env("FLUI_FIXTURE_TARGET_LIBS", &target_libs)
        .env_remove("RUSTC")
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .args(["build", "web", selector, selected, "--json"])
        .args(release.then_some("--release"))
        .output()
        .expect("run web build selector");
    assert!(!output.status.success(), "fixture compilation must refuse");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("selected fixture Cargo args:"), "{stderr}");
    // A package is named to cargo by its id (`…#<name>@<version>`), which a
    // dependency of the same name cannot make ambiguous.
    let reached = if selector == "--example" {
        stderr.contains(&format!("\"--example\", \"{selected}\""))
    } else {
        stderr
            .split("\"--package\", \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .is_some_and(|spec| spec.ends_with(&format!("#{selected}@0.1.0")))
    };
    assert!(reached, "{stderr}");
    // The web builder takes its mode from `mode_args`: a release build is
    // cargo's release profile with the facade's ceiling, a debug build
    // neither.
    let mode = [
        "\"--release\"",
        "\"--features\", \"flui/release-max-level-info\"",
    ];
    assert_eq!(
        mode.map(|arg| stderr.contains(arg)),
        [release; 2],
        "release {release}: {stderr}"
    );
}

fn web_example_selector_reaches_the_requested_example() {
    web_selector_reaches_cargo("--example", "selected-demo", false);
}

fn web_package_selector_reaches_the_requested_package() {
    web_selector_reaches_cargo("--package", "selected-web-app", false);
}

fn web_release_build_names_the_facade_ceiling() {
    web_selector_reaches_cargo("--package", "selected-web-app", true);
}

fn android_example_selection_is_rejected_before_sdk_discovery() {
    flui()
        .args(["build", "android", "--example", "demo", "--json"])
        .assert()
        .failure()
        .code(2)
        .stderr(predicates::str::contains(
            "--example and --package are unsupported",
        ));
}

fn android_package_selection_is_rejected_before_sdk_discovery() {
    flui()
        .args(["build", "android", "--package", "app", "--json"])
        .assert()
        .failure()
        .code(2)
        .stderr(predicates::str::contains(
            "--example and --package are unsupported",
        ));
}

#[test]
fn platform_build_selectors_reach_the_selected_cargo_unit_or_refuse() {
    crate::test_cases::run_cases(&[
        (
            "web_example_selector_reaches_the_requested_example",
            web_example_selector_reaches_the_requested_example,
        ),
        (
            "web_package_selector_reaches_the_requested_package",
            web_package_selector_reaches_the_requested_package,
        ),
        (
            "web_release_build_names_the_facade_ceiling",
            web_release_build_names_the_facade_ceiling,
        ),
        (
            "android_example_selection_is_rejected_before_sdk_discovery",
            android_example_selection_is_rejected_before_sdk_discovery,
        ),
        (
            "android_package_selection_is_rejected_before_sdk_discovery",
            android_package_selection_is_rejected_before_sdk_discovery,
        ),
    ]);
}

/// `flui build` keeps the project's `.cargo/config.toml` naming the
/// identifier in `flui.toml` before anything compiles, rewriting that one key
/// and keeping every other line; a file already in line is left as it is.
#[test]
fn build_brings_the_cargo_env_in_line_with_the_app_identifier() {
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path();
    std::fs::write(
        root.join("flui.toml"),
        "[app]\nname = \"sync-check\"\nversion = \"0.1.0\"\nid = \"com.test.sync_check\"\n",
    )
    .expect("write flui.toml");
    // Not a manifest cargo accepts, so the build stops at cargo.
    std::fs::write(root.join("Cargo.toml"), "[package]\n").expect("write Cargo.toml");
    std::fs::create_dir(root.join(".cargo")).expect("create .cargo");
    let config = root.join(".cargo").join("config.toml");
    std::fs::write(
        &config,
        "# kept by hand\n[term]\nverbose = false\n\n[env]\nFLUI_APP_ID = \"com.old.app\" # stale\nOTHER = \"kept\"\n",
    )
    .expect("write .cargo/config.toml");

    let build = || {
        flui()
            .current_dir(root)
            .args(["build", "desktop"])
            .output()
            .expect("run flui build desktop")
    };
    assert!(
        !build().status.success(),
        "the stand-in manifest fails cargo"
    );
    let synced = std::fs::read_to_string(&config).expect("read .cargo/config.toml");
    let table: toml::Table = toml::from_str(&synced).expect("still TOML");
    assert_eq!(
        table["env"]["FLUI_APP_ID"].as_str(),
        Some("com.test.sync_check"),
        "{synced}"
    );
    assert_eq!(table["env"]["OTHER"].as_str(), Some("kept"), "{synced}");
    assert_eq!(table["term"]["verbose"].as_bool(), Some(false), "{synced}");
    assert!(synced.starts_with("# kept by hand\n"), "{synced}");

    assert!(!build().status.success());
    assert_eq!(
        std::fs::read_to_string(&config).expect("read .cargo/config.toml"),
        synced,
        "a file already in line is not rewritten"
    );
}

/// A `[platforms]` table FLUI cannot honour fails the build before anything
/// is compiled or an SDK is looked for, naming the table and, below the floor
/// or above the Android target, both values (ADR-0244 §10).
#[test]
fn a_platform_min_flui_cannot_honour_is_refused_before_building() {
    let cases = [
        (
            "android",
            "[platforms.android]\nmin = 21\n",
            "[platforms.android] min = 21 is below FLUI's floor for android, 23",
        ),
        (
            "android",
            "[platforms.android]\nmin = 1000\n",
            "[platforms.android] min = 1000 is above the targetSdk FLUI declares",
        ),
        (
            "desktop",
            "[platforms.ios]\nmin = \"12.0\"\n",
            "[platforms.ios] min = \"12.0\" is below FLUI's floor for ios, 15.0",
        ),
        (
            "desktop",
            "[platforms.web]\nmin = 1\n",
            "[platforms.web] takes no `min`",
        ),
    ];
    let mut failures = Vec::new();
    for (platform, table, expected) in cases {
        let project = TempDir::new().expect("project dir");
        std::fs::write(
            project.path().join("flui.toml"),
            format!(
                "[app]\nname = \"floor_app\"\nversion = \"0.1.0\"\nid = \
                 \"com.example.floor_app\"\n\n{table}"
            ),
        )
        .expect("write flui.toml");
        std::fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"floor_app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .expect("write Cargo.toml");
        let output = flui()
            .current_dir(project.path())
            .args(["build", platform])
            .output()
            .expect("run flui build");
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.success() || !stderr.contains(expected) {
            failures.push(format!("{platform} with {table:?}: {stderr}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A binary that names `required-features` is built with them on, where cargo refuses the target
/// without them.
#[test]
fn a_build_turns_on_the_features_its_target_requires() {
    let project = TempDir::new().expect("project dir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("the sources");
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n\
         [features]\nmaps = []\nsync = []\n\
         [[bin]]\nname = \"app\"\npath = \"src/main.rs\"\nrequired-features = [\"maps\", \"sync\"]\n",
    )
    .expect("the manifest");
    std::fs::write(
        root.join("src/main.rs"),
        "#[cfg(all(feature = \"maps\", feature = \"sync\"))]\nfn main() {}\n",
    )
    .expect("the binary");
    let output = flui()
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .args(["build", "desktop"])
        .output()
        .expect("run flui build desktop");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
}

/// `flui build desktop --release` builds through the facade's release
/// ceiling (ADR-0398 §2): the stand-in facade refuses to compile without it,
/// so the build succeeds only when the desktop builder names it.
#[test]
fn a_desktop_release_build_compiles_the_facade_with_its_ceiling() {
    let fixture = TempDir::new().expect("desktop release fixture");
    let root = fixture.path();
    let facade = root.join("facade");
    std::fs::create_dir_all(facade.join("src")).expect("facade directory");
    std::fs::write(
        facade.join("Cargo.toml"),
        "[package]\nname = \"flui\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\nrelease-max-level-info = []\n",
    )
    .expect("facade manifest");
    std::fs::write(
        facade.join("src/lib.rs"),
        "#[cfg(not(feature = \"release-max-level-info\"))]\ncompile_error!(\"FLUI_BUILT_WITHOUT_THE_CEILING\");\n",
    )
    .expect("facade library");
    let app = root.join("app");
    std::fs::create_dir_all(app.join("src")).expect("app directory");
    std::fs::write(
        app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n[dependencies]\nflui = { path = \"../facade\" }\n",
    )
    .expect("app manifest");
    std::fs::write(app.join("src/main.rs"), "use flui as _;\n\nfn main() {}\n").expect("app main");
    let output = flui()
        .current_dir(&app)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"))
        // The profile line is matched as text, which cargo's colours would split.
        .env("CARGO_TERM_COLOR", "never")
        .args(["build", "desktop", "--release", "--json"])
        .output()
        .expect("run flui build desktop --release");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Finished `release` profile"), "{stderr}");
}

/// A project that declares an associated domain, with `table` as its
/// `[signing.apple]` and a stand-in profile at `signing/notes.mobileprovision`.
fn signing_project(table: &str) -> TempDir {
    let project = TempDir::new().expect("project dir");
    let root = project.path();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n\
         [package.metadata.flui.declares]\nschema = 3\n\
         associated-domains = [\"notes.example.com\"]\n",
    )
    .expect("write Cargo.toml");
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
    std::fs::write(
        root.join("flui.toml"),
        format!(
            "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n\n\
             [signing.apple]\n{table}"
        ),
    )
    .expect("write flui.toml");
    std::fs::create_dir_all(root.join("signing")).expect("signing dir");
    std::fs::write(
        root.join("signing/notes.mobileprovision"),
        b"a CMS envelope",
    )
    .expect("write the profile");
    project
}

const CERTIFICATE: &str = "identity = \"Apple Development: Jane Doe (ABCDE12345)\"\n";

/// Each signing `flui.toml` cannot be built with is refused before anything
/// compiles, naming what to change: no `target` directory is made. A macOS
/// bundle is staged, and so its signing resolved, only on a Mac, so off one
/// its refusal is the dry run's.
#[test]
fn an_apple_signing_refusal_is_made_before_the_compile() {
    let macos: &[&str] = if cfg!(target_os = "macos") {
        &["build", "macos"]
    } else {
        &["build", "macos", "--dry-run"]
    };
    let mut cases: Vec<(&[&str], String, &str)> = vec![
        (
            &["build", "ios"],
            format!("{CERTIFICATE}team = \"ABCDE12345\"\n"),
            "names an identity but no `ios_profile`",
        ),
        (
            &["build", "ios"],
            "identity = \"-\"\n".to_owned(),
            "an iOS device runs no ad hoc signed application",
        ),
        (
            &["build", "ios"],
            format!(
                "{CERTIFICATE}team = \"ABCDE12345\"\nios_profile = \"signing/gone.mobileprovision\"\n"
            ),
            "which does not exist",
        ),
        (
            &["build", "ios"],
            "identity = \"Apple Distribution: Acme Inc (ABCDE12345)\"\nteam = \"ZZZZZ99999\"\n\
             ios_profile = \"signing/notes.mobileprovision\"\n"
                .to_owned(),
            "is a certificate of team ABCDE12345",
        ),
        (
            &["build", "ios"],
            "identity = \"--deep\"\n".to_owned(),
            "[signing.apple] identity `--deep` is not a signing identity",
        ),
        (
            macos,
            CERTIFICATE.to_owned(),
            "declares the associated domains notes.example.com",
        ),
    ];
    if !cfg!(target_os = "macos") {
        cases.push((
            &["build", "ios"],
            format!(
                "{CERTIFICATE}team = \"ABCDE12345\"\nios_profile = \"signing/notes.mobileprovision\"\n"
            ),
            "which only macOS has",
        ));
    }
    let mut failures = Vec::new();
    for (args, table, expected) in cases {
        let project = signing_project(&table);
        let output = flui()
            .current_dir(project.path())
            .env("CARGO_NET_OFFLINE", "true")
            .args(args)
            .output()
            .expect("run flui build");
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.success()
            || !stderr.contains(expected)
            || project.path().join("target").exists()
        {
            failures.push(format!("{args:?} with {table:?}: {stderr}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Off a Mac `flui build macos` stages no bundle, so it resolves no signing
/// plan and refuses nothing of `[signing.apple]`: it says the executable it
/// copies is not signed, before cargo runs.
#[test]
fn a_mac_build_off_a_mac_signs_nothing_and_says_so() {
    if cfg!(target_os = "macos") {
        // A Mac stages and signs the bundle; the refusal of this table there
        // is a case of `an_apple_signing_refusal_is_made_before_the_compile`.
        return;
    }
    let project = signing_project(CERTIFICATE);
    let output = flui()
        .current_dir(project.path())
        .env("CARGO_NET_OFFLINE", "true")
        .args(["build", "macos"])
        .output()
        .expect("run flui build macos");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("this host copies the bare executable, which is not signed"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("declares the associated domains"),
        "no signing plan is resolved: {stderr}"
    );

    // With `--json` no plan event is emitted either. This host compiles no
    // macOS executable, so `build.done` carries no artifact here; the
    // `binary` artifact reported `unsigned` is held by
    // `an_unbundled_mac_build_says_it_signs_nothing`.
    let json = flui()
        .current_dir(project.path())
        .env("CARGO_NET_OFFLINE", "true")
        .args(["build", "macos", "--json"])
        .output()
        .expect("run flui build macos --json");
    let events = ndjson_events(&json.stdout);
    let names: Vec<&str> = events
        .iter()
        .filter_map(|event| event["event"].as_str())
        .collect();
    assert_eq!(names.first(), Some(&"build.start"), "{events:?}");
    assert!(!names.contains(&"build.plan"), "{events:?}");
}

/// `flui build ios --dry-run` prints how the bundle would be signed: the
/// profile read and its bytes decoded, where nested code is looked for,
/// those bytes written into the bundle,
/// `codesign` with the entitlements file and the verification, and the
/// entitlements with the declared domain; it compiles nothing and writes
/// nothing of its own. With `--json` it is the `build.plan` event between
/// `build.start` and a `build.done` that says `dry_run`. A dry run is
/// refused for a platform that signs no bundle.
#[test]
fn a_dry_run_prints_the_signing_plan_and_builds_nothing() {
    let project = signing_project(&format!(
        "{CERTIFICATE}team = \"ABCDE12345\"\nios_profile = \"signing/notes.mobileprovision\"\n"
    ));
    let root = project.path();
    // On a Mac the dry run decodes the profile with `security cms -D`, which
    // refuses the test's profile: no test can sign one. The decoded
    // profile's plan is held by the plan tests of `apple_signing`, with
    // the decoder answered.
    if !cfg!(target_os = "macos") {
        let output = flui()
            .current_dir(root)
            .env("CARGO_NET_OFFLINE", "true")
            .args(["build", "ios", "--dry-run"])
            .output()
            .expect("run flui build ios --dry-run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let profile = root.join("signing/notes.mobileprovision");
        for expected in [
            "Signing: signed with the application's certificate".to_owned(),
            format!("read {}, refused past 1048576 bytes", profile.display()),
            "security cms -D -i <a temporary file holding the bytes read>".to_owned(),
            "Frameworks/*.framework, Frameworks/*.dylib: codesign --force --sign 'Apple \
             Development: Jane Doe (ABCDE12345)' <item>"
                .to_owned(),
            format!("write the bytes read from {} to ", profile.display()),
            "notes.app/embedded.mobileprovision".to_owned(),
            "codesign --force --sign 'Apple Development: Jane Doe (ABCDE12345)' --entitlements \
             notes.entitlements"
                .to_owned(),
            "codesign --verify --deep --strict --verbose=2".to_owned(),
            "notes.entitlements, written in the scratch directory:\n<?xml".to_owned(),
            "<string>applinks:notes.example.com</string>".to_owned(),
            "<string>ABCDE12345.com.example.notes</string>".to_owned(),
            "This host has no `codesign`".to_owned(),
        ] {
            assert!(stdout.contains(&expected), "{expected}\n{stdout}");
        }
        assert!(!root.join("target").exists(), "a dry run compiles nothing");
        assert!(
            !root.join(".cargo").exists(),
            "a dry run leaves the cargo configuration as it is"
        );
    }

    let unsigned = signing_project("team = \"ABCDE12345\"\n");
    let json = flui()
        .current_dir(unsigned.path())
        .env("CARGO_NET_OFFLINE", "true")
        .args(["build", "macos", "--dry-run", "--json", "--output", "dist"])
        .output()
        .expect("run flui build macos --dry-run --json");
    let events = ndjson_events(&json.stdout);
    let names: Vec<&str> = events
        .iter()
        .filter_map(|event| event["event"].as_str())
        .collect();
    assert_eq!(
        names,
        ["build.start", "build.plan", "build.done"],
        "{events:?}"
    );
    let bundle = unsigned
        .path()
        .canonicalize()
        .expect("the project")
        .join("dist/notes.app");
    assert_eq!(
        events[1],
        serde_json::json!({
            "event": "build.plan",
            "signing": "unsigned",
            "bundle": bundle.display().to_string(),
            "entitlements_file": null,
            "entitlements": null,
            "before_compile": [],
            "nested_code": [],
            "after_staging": [],
            "notes": [
                "No [signing.apple] identity in flui.toml: the bundle is not signed; the links \
                 of its associated domains (notes.example.com) do not open it until it is \
                 signed with a certificate and a profile that allows them"
            ],
        })
    );
    assert_eq!(events[2]["ok"], true, "{}", events[2]);
    assert_eq!(events[2]["dry_run"], true, "{}", events[2]);
    assert_eq!(
        events[2]["artifacts"],
        serde_json::json!([]),
        "{}",
        events[2]
    );
    assert!(!unsigned.path().join("target").exists());
    assert!(!unsigned.path().join("dist").exists());

    let refused = flui()
        .current_dir(unsigned.path())
        .args(["build", "android", "--dry-run"])
        .output()
        .expect("run flui build android --dry-run");
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("--dry-run shows how an iOS or macOS bundle is signed"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
}

/// `--msix` is refused, naming the flag, for a platform other than Windows,
/// and a Windows package outside a FLUI project is refused before anything
/// compiles: its identity comes from flui.toml.
#[test]
fn msix_is_refused_where_no_package_can_be_made() {
    flui()
        .args(["build", "linux", "--msix"])
        .assert()
        .failure()
        .code(2)
        .stderr(predicates::str::contains("--msix is a Windows-only option"));

    let tmp = TempDir::new().expect("empty temp dir");
    std::fs::write(
        tmp.path().join("Cargo.toml"),
        "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("a manifest");
    flui()
        .current_dir(tmp.path())
        .args(["build", "windows", "--msix"])
        .assert()
        .failure()
        .stderr(predicates::str::contains(
            "--msix packages the application flui.toml describes",
        ));
}

/// The package's project is the `flui.toml` of the directory the build runs
/// in, whose cargo configuration and assets the build reads: a member crate
/// under a directory that holds `flui.toml` is refused, before anything
/// compiles, rather than packaged with the identity above it.
#[test]
fn msix_reads_the_project_of_the_build_directory() {
    let workspace = TempDir::new().expect("empty temp dir");
    std::fs::write(
        workspace.path().join("flui.toml"),
        "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n",
    )
    .expect("a flui.toml");
    let member = workspace.path().join("member");
    std::fs::create_dir_all(&member).expect("the member");
    std::fs::write(
        member.join("Cargo.toml"),
        "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("a manifest");
    flui()
        .current_dir(&member)
        .args(["build", "windows", "--msix"])
        .assert()
        .failure()
        .stderr(predicates::str::contains(format!(
            "{} holds no flui.toml",
            member.display()
        )));
}

/// What `flui.toml` states that no package holds, an identity or a Windows
/// floor, reaches the user in the text the build prints for every MSIX
/// refusal, before the application compiles: no `build_rust` phase starts and
/// no `target` directory is made.
#[test]
fn an_msix_refusal_of_the_project_comes_before_the_compile() {
    let long_id = "com.example.an_application_name_longer_than_a_package_takes";
    for (rest, refusal) in [
        (
            format!("id = \"{long_id}\"\n"),
            format!("MSIX: flui.toml: [app] id `{long_id}` names no MSIX package"),
        ),
        (
            "id = \"com.example.notes\"\n[platforms.windows]\nmin = 65536\n".to_string(),
            "MSIX: flui.toml: [platforms.windows] min = 65536 is above 65535".to_string(),
        ),
    ] {
        let project = TempDir::new().expect("empty temp dir");
        std::fs::write(
            project.path().join("flui.toml"),
            format!("[app]\nname = \"notes\"\nversion = \"0.1.0\"\n{rest}"),
        )
        .expect("a flui.toml");
        std::fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
        )
        .expect("a manifest");
        std::fs::create_dir_all(project.path().join("src")).expect("the sources");
        std::fs::write(project.path().join("src").join("main.rs"), "fn main() {}\n")
            .expect("a main");
        let output = flui()
            .current_dir(project.path())
            .args(["--json", "build", "windows", "--msix"])
            .output()
            .expect("flui build windows --msix");
        assert!(!output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            format!("{stdout}{stderr}").contains(&refusal),
            "{stdout}\n{stderr}"
        );
        assert!(!stdout.contains("build_rust"), "{stdout}");
        assert!(!project.path().join("target").exists());
    }
}

/// A project that names no `[signing.windows] publisher` is told, before
/// the application compiles, that its package is a test package and how it
/// installs.
#[cfg(unix)]
#[test]
fn an_msix_test_package_is_announced_before_the_compile() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = TempDir::new().expect("empty temp dir");
    std::fs::write(
        project.path().join("flui.toml"),
        "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n",
    )
    .expect("a flui.toml");
    std::fs::write(
        project.path().join("Cargo.toml"),
        "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
    )
    .expect("a manifest");
    std::fs::create_dir_all(project.path().join("src")).expect("the sources");
    std::fs::write(project.path().join("src").join("main.rs"), "fn main() {}\n").expect("a main");
    // A packager on PATH, so the plan is made; the compile that follows
    // is not this test's concern.
    let bin = TempDir::new().expect("empty temp dir");
    let makemsix = bin.path().join("makemsix");
    std::fs::write(&makemsix, "#!/bin/sh\nexit 0\n").expect("a packager");
    std::fs::set_permissions(&makemsix, std::fs::Permissions::from_mode(0o755))
        .expect("an executable packager");
    let path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .expect("a PATH");
    let output = flui()
        .current_dir(project.path())
        .env("PATH", path)
        .args(["build", "windows", "--msix"])
        .output()
        .expect("flui build windows --msix");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let announced = stderr
        .find("the MSIX package is a test package")
        .unwrap_or_else(|| panic!("no test-package notice: {stderr}"));
    assert!(
        stderr.contains("Add-AppxPackage -AllowUnsigned"),
        "{stderr}"
    );
    // The notice precedes the first word of the compile.
    if let Some(compiling) = stderr.find("Building for target") {
        assert!(announced < compiling, "{stderr}");
    }
}

/// A build that misses a program exits as `flui doctor` would, 3, and not as
/// the project's own failure, whichever program it starts first.
#[cfg(unix)]
#[test]
fn a_build_without_a_toolchain_is_the_environments_failure() {
    let project = TempDir::new().expect("empty temp dir");
    std::fs::write(
        project.path().join("flui.toml"),
        "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n",
    )
    .expect("a flui.toml");
    std::fs::write(
        project.path().join("Cargo.toml"),
        "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
    )
    .expect("a manifest");
    let nothing = TempDir::new().expect("empty temp dir");
    for (platform, missing) in [
        (&["windows", "--msix"][..], "cargo not found"),
        (&["web"], "rustc not found"),
    ] {
        flui()
            .current_dir(project.path())
            .env("PATH", nothing.path())
            .env_remove("CARGO")
            .env_remove("RUSTC")
            .arg("build")
            .args(platform)
            .assert()
            .code(3)
            .stderr(predicates::str::contains(missing));
    }
}

/// An AppImage is named by the executable cargo writes, which is not always
/// the package's name: a directory that stands there is refused before the
/// compile.
#[cfg(target_os = "linux")]
#[test]
fn an_appimage_is_named_by_the_executable_before_the_compile() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = TempDir::new().expect("empty temp dir");
    let bin = TempDir::new().expect("empty temp dir");
    let write = |path: &str, content: &str| {
        let path = project.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        std::fs::write(path, content).expect("a file");
    };
    write(
        "flui.toml",
        "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n\
         icon = \"icon.png\"\n",
    );
    write(
        "Cargo.toml",
        "[package]\nname = \"my-app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
         [[bin]]\nname = \"notes\"\npath = \"src/main.rs\"\n[workspace]\n",
    );
    write("src/main.rs", "fn main() {}\n");
    image::RgbImage::new(1024, 1024)
        .save(project.path().join("icon.png"))
        .expect("an icon");
    for tool in ["appimagetool", "file"] {
        let tool = bin.path().join(tool);
        std::fs::write(&tool, "#!/bin/sh\nexit 1\n").expect("a tool");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755))
            .expect("an executable tool");
    }
    // The triple `flui build linux` names on every host.
    let package = "notes-x86_64.AppImage";
    std::fs::create_dir_all(project.path().join("out").join(package)).expect("a directory");
    let path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .expect("a PATH");
    flui()
        .current_dir(project.path())
        .env("PATH", path)
        .args(["build", "linux", "--appimage", "--output", "out"])
        .assert()
        .code(4)
        .stderr(predicates::str::contains(format!(
            "{package} is not a file"
        )));
    assert!(!project.path().join("target").exists());
}
