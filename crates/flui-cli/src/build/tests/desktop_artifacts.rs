//! Real Cargo fixtures exercise artifact discovery without building FLUI apps.
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::build::desktop::DesktopBuilder;
use crate::build::{BuildUnit, BuilderContextBuilder, Platform, Profile};

const FIXTURE_ROOT: &str = "FLUI_DESKTOP_FIXTURE_ROOT";
const FIXTURE_CASE: &str = "FLUI_DESKTOP_FIXTURE_CASE";

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("file parent")).expect("directory");
    std::fs::write(path, contents).expect("fixture file");
}

fn fixture(case: &str) {
    let temp = tempfile::tempdir().expect("fixture");
    let root = temp.path().join("app");
    let target = temp.path().join("external target with spaces");
    write(
        &root,
        "Cargo.toml",
        "[workspace]\n[package]\nname = \"artifact-probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(&root, "src/main.rs", "fn main() {}\n");
    write(&root, "examples/demo.rs", "fn main() {}\n");
    write(
        &root,
        "build.rs",
        "fn main() { println!(\"cargo:warning=fixture build script diagnostic\"); }\n",
    );
    if case == "default-run" || case == "ambiguous" {
        write(&root, "src/bin/other.rs", "fn main() {}\n");
        if case == "default-run" {
            write(
                &root,
                "Cargo.toml",
                "[workspace]\n[package]\nname = \"artifact-probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\ndefault-run = \"other\"\n",
            );
        }
    }
    if case.starts_with("workspace") || case.starts_with("virtual") {
        write(
            &root,
            "Cargo.toml",
            if case == "virtual-ambiguous" || case == "virtual-examples" {
                "[workspace]\nmembers = [\"apps/*\"]\nresolver = \"3\"\n"
            } else {
                "[workspace]\nmembers = [\"apps/*\"]\ndefault-members = [\"apps/selected\"]\nresolver = \"3\"\n"
            },
        );
        for (directory, name) in [("selected", "selected-app"), ("other", "other-app")] {
            write(
                &root,
                &format!("apps/{directory}/Cargo.toml"),
                &format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[[bin]]\nname = \"custom-name\"\npath = \"src/main.rs\"\n"
                ),
            );
            write(
                &root,
                &format!("apps/{directory}/src/main.rs"),
                &format!("fn main() {{ println!(\"{name}\"); }}\n"),
            );
            write(
                &root,
                &format!("apps/{directory}/examples/demo.rs"),
                "fn main() {}\n",
            );
        }
    }
    if case == "library-example" {
        write(
            &root,
            "Cargo.toml",
            "[workspace]\n[package]\nname = \"artifact-probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[[example]]\nname = \"demo\"\ncrate-type = [\"lib\"]\n",
        );
        write(&root, "examples/demo.rs", "pub fn helper() {}\n");
    }
    if case == "config" {
        let document = toml::Table::from_iter([(
            "build".into(),
            toml::Value::Table(toml::Table::from_iter([(
                "target-dir".into(),
                toml::Value::String(target.to_string_lossy().into_owned()),
            )])),
        )]);
        write(
            &root,
            ".cargo/config.toml",
            &toml::to_string(&document).expect("config TOML"),
        );
    }
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args([
            "--exact",
            "build::tests::desktop_artifacts::desktop_uses_cargos_external_target_directory",
            "--nocapture",
        ])
        .env(FIXTURE_ROOT, &root)
        .env(FIXTURE_CASE, case)
        .env("CARGO_NET_OFFLINE", "true");
    if case == "config" {
        command.env_remove("CARGO_TARGET_DIR");
    } else {
        command.env("CARGO_TARGET_DIR", &target);
    }
    let output = command.output().expect("fixture subprocess");
    assert!(
        output.status.success(),
        "{case}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // The worker is this test binary running one named test. libtest names
    // unit tests by module path, so a short name matches nothing, exits 0
    // and silently proves nothing; require the one test to have run.
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{case}: the worker test did not run:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if case == "cached-failure" {
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("cannot find value `missing_fixture_symbol`"),
            "compiler cause must remain visible: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn worker(root: PathBuf, case: &str) {
    let runtime = tokio::runtime::Runtime::new().expect("test runtime");
    let unit = match case {
        "external" | "virtual-examples" | "library-example" => BuildUnit::Example("demo".into()),
        "workspace" => BuildUnit::Package("other-app".into()),
        _ => BuildUnit::DefaultBinary,
    };
    // A current member must win over the virtual root's default members.
    let cwd = if case == "workspace-current" {
        root.join("apps/other")
    } else {
        root.clone()
    };
    let ctx = BuilderContextBuilder::new(cwd)
        .platform(Platform::Desktop { target: None })
        .profile(Profile::Debug)
        .target(unit)
        .output_dir(root.join("staged"))
        .build();
    let builder = DesktopBuilder::new();
    let result = runtime.block_on(builder.build_rust(&ctx));
    if matches!(
        case,
        "ambiguous" | "virtual-ambiguous" | "virtual-examples" | "library-example"
    ) {
        assert!(
            result
                .expect_err("ambiguous/nonexecutable selection must fail")
                .to_string()
                .contains("expected one executable")
        );
        return;
    }
    let artifacts = result.expect("discover Cargo executable");
    let executable = artifacts.executable.as_ref().expect("binary artifact");
    let external = root
        .parent()
        .expect("fixture parent")
        .join("external target with spaces")
        .canonicalize()
        .expect("target path");
    assert!(
        executable
            .canonicalize()
            .expect("artifact path")
            .starts_with(external)
    );
    let expected_name = match case {
        "default-run" => "other",
        name if name.starts_with("workspace") || name == "virtual" => "custom-name",
        "external" => "demo",
        _ => "artifact-probe",
    };
    assert_eq!(executable.file_stem().expect("stem"), expected_name);
    let expected_package = match case {
        "workspace" | "workspace-current" => Some("other-app"),
        "virtual" => Some("selected-app"),
        _ => None,
    };
    if let Some(expected_package) = expected_package {
        let output = Command::new(executable)
            .output()
            .expect("run selected host executable");
        assert!(output.status.success(), "selected executable must succeed");
        assert_eq!(
            String::from_utf8(output.stdout)
                .expect("package marker")
                .trim(),
            expected_package,
            "equal binary names must not hide the selected package's identity"
        );
    }
    let staged = runtime
        .block_on(std::future::ready(DesktopBuilder::build_platform(
            &ctx, &artifacts,
        )))
        .expect("stage executable");
    assert_eq!(
        std::fs::read(staged.app_binary).expect("staged bytes"),
        std::fs::read(executable).expect("built bytes")
    );
    if case == "cached-failure" {
        let cached = runtime
            .block_on(builder.build_rust(&ctx))
            .expect("cached build returns artifact");
        assert_eq!(cached.executable, artifacts.executable);
        write(
            &root,
            "src/main.rs",
            "fn main() { missing_fixture_symbol; }\n",
        );
        assert!(
            runtime.block_on(builder.build_rust(&ctx)).is_err(),
            "failed Cargo must not return the existing stale executable"
        );
        assert!(
            executable.is_file(),
            "stale executable exists to challenge selection"
        );
    }
}

#[test]
fn desktop_uses_cargos_external_target_directory() {
    if let Some(root) = std::env::var_os(FIXTURE_ROOT) {
        worker(
            PathBuf::from(root),
            &std::env::var(FIXTURE_CASE).expect("case"),
        );
    } else {
        fixture("external");
    }
}
#[test]
fn default_run_and_ambiguous_bins_are_distinguished() {
    fixture("default-run");
    fixture("ambiguous");
}

/// A Linux build stages the desktop entry of the member it compiled. In a
/// workspace of two applications that cargo builds together at the root,
/// the entry registers the built one's scheme and not its sibling's. (A
/// macOS host stages a bundle from the same declarations instead.)
#[cfg(not(target_os = "macos"))]
#[test]
fn a_desktop_entry_registers_what_the_built_member_opens() {
    use crate::build::{AppBundle, BuildArtifacts, BuiltPackage};

    let temp = tempfile::tempdir().expect("fixture");
    let root = temp.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"notes\", \"sketch\"]\nresolver = \"3\"\n",
    );
    for name in ["notes", "sketch"] {
        write(
            root,
            &format!("{name}/Cargo.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                 [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"{name}\"]\n"
            ),
        );
        write(root, &format!("{name}/src/main.rs"), "fn main() {}\n");
    }
    write(root, "built/notes", "a stand-in for the linked executable");
    let ctx = BuilderContextBuilder::new(root.to_path_buf())
        .platform(Platform::Desktop {
            target: Some("x86_64-unknown-linux-gnu".into()),
        })
        .profile(Profile::Debug)
        .bundle(AppBundle::new("Notes", "com.example.notes".to_owned()).declared())
        .output_dir(root.join("staged"))
        .build();
    let artifacts = BuildArtifacts {
        rust_libs: Vec::new(),
        executable: Some(root.join("built/notes")),
        package: Some(BuiltPackage {
            name: "notes".into(),
            version: "0.1.0".into(),
            links_dev_dependencies: false,
            required_features: Vec::new(),
        }),
    };
    DesktopBuilder::build_platform(&ctx, &artifacts).expect("the build is staged");
    let entry =
        std::fs::read_to_string(root.join("staged/share/applications/com.example.notes.desktop"))
            .expect("the desktop entry");
    assert!(
        entry.contains("MimeType=x-scheme-handler/notes;\n"),
        "the built member's scheme alone: {entry}"
    );
}

/// No build compiles an application id in by itself: whichever target, and
/// whether its bundle's identifier is declared or derived from the directory,
/// cargo gets no `FLUI_APP_ID`, which reaches the application only from the
/// project's cargo configuration (`flui.toml`'s `[app] id`). Two examples of
/// one directory are therefore never compiled with one derived identity.
#[test]
fn a_build_compiles_no_application_id_in_by_itself() {
    use crate::build::AppBundle;

    let root = tempfile::tempdir().expect("fixture");
    let derived = AppBundle::new("examples", "dev.flui.examples".to_owned());
    let declared = AppBundle::new("Notes", "com.example.notes".to_owned()).declared();
    for target in [
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-pc-windows-msvc",
        "aarch64-apple-darwin",
    ] {
        for bundle in [&derived, &declared] {
            let ctx = BuilderContextBuilder::new(root.path().to_path_buf())
                .platform(Platform::Desktop {
                    target: Some(target.into()),
                })
                .profile(Profile::Debug)
                .bundle(bundle.clone())
                .build();
            let env = DesktopBuilder::cargo_env(&ctx, target);
            assert!(
                env.iter()
                    .all(|(name, _)| *name != crate::config::APP_ID_ENV),
                "{target} {}: {env:?}",
                bundle.identifier
            );
        }
    }
}
