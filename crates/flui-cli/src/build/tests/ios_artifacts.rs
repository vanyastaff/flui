//! Cargo artifact acceptance without Xcode app packaging. Host fixtures are portable.
use crate::build::{
    BuildArtifacts, BuildUnit, BuilderContextBuilder, BuiltPackage, IosBuilder, Platform, Profile,
};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

const ROOT: &str = "FLUI_IOS_ARTIFACT_FIXTURE_ROOT";
const CASE: &str = "FLUI_IOS_ARTIFACT_FIXTURE_CASE";
const TARGETS: &str = "FLUI_IOS_ARTIFACT_FIXTURE_TARGETS";
fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, text).expect("fixture file");
}
fn manifest(name: &str, library: &str) -> String {
    format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[lib]\nname = \"{library}\"\ncrate-type = [\"rlib\", \"staticlib\"]\n"
    )
}
fn fixture(case: &str, targets: &str) {
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fixture.path().join("app");
    let external = fixture.path().join("external target with spaces");
    write(
        &root,
        "Cargo.toml",
        &format!(
            "[workspace]\n{}",
            manifest("ios-artifact-probe", "custom_bridge")
        ),
    );
    write(
        &root,
        "src/lib.rs",
        "pub fn fixture_value() -> u32 { 42 }\n",
    );
    write(&root, "examples/demo.rs", "fn main() {}\n");
    if case == "application" {
        write(&root, "src/main.rs", "fn main() {}\n");
    }
    write(
        &root,
        "build.rs",
        "fn main() { println!(\"cargo:warning=artifact fixture\"); }\n",
    );
    write(
        &root,
        "platforms/ios/Frameworks/keep.txt",
        "unrelated framework asset",
    );
    if case.starts_with("workspace") || case.starts_with("virtual") {
        let defaults = if case == "virtual-ambiguous" {
            ""
        } else {
            "default-members = [\"apps/selected\"]\n"
        };
        write(
            &root,
            "Cargo.toml",
            &format!("[workspace]\nmembers = [\"apps/*\"]\nresolver = \"3\"\n{defaults}"),
        );
        for name in ["selected", "other"] {
            write(
                &root,
                &format!("apps/{name}/Cargo.toml"),
                &manifest(&format!("{name}-app"), &format!("{name}_bridge")),
            );
            write(
                &root,
                &format!("apps/{name}/src/lib.rs"),
                "pub fn value() {}\n",
            );
        }
    }
    if case == "missing-staticlib" || case == "staticlib-example-only" {
        write(
            &root,
            "Cargo.toml",
            "[workspace]\n[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[[example]]\nname=\"demo\"\ncrate-type=[\"staticlib\"]\n",
        );
        if case == "missing-staticlib" {
            write(
                &root,
                "Cargo.toml",
                "[workspace]\n[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
            );
        }
    }
    if case == "default-run" {
        write(
            &root,
            "Cargo.toml",
            &format!(
                "[workspace]\n{}",
                manifest("ios-artifact-probe", "custom_bridge")
                    .replace("[lib]", "default-run=\"other\"\n[lib]")
            ),
        );
        write(&root, "src/bin/other.rs", "fn main() {}\n");
    }
    if case == "config" {
        let config = toml::Table::from_iter([(
            "build".into(),
            toml::Value::Table(toml::Table::from_iter([(
                "target-dir".into(),
                toml::Value::String(external.to_str().expect("UTF8 fixture").into()),
            )])),
        )]);
        write(
            &root,
            ".cargo/config.toml",
            &toml::to_string(&config).expect("config"),
        );
    }
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args([
            "--exact",
            "build::tests::ios_artifacts::ios_cargo_artifact_fixtures",
            "--nocapture",
        ])
        .env(ROOT, &root)
        .env(CASE, case)
        .env(TARGETS, targets)
        .env("FLUI_IOS_EXPECTED_TARGET", &external)
        .env("CARGO_NET_OFFLINE", "true");
    if case == "config" {
        command.env_remove("CARGO_TARGET_DIR");
    } else {
        command.env("CARGO_TARGET_DIR", &external);
    }
    let output = command.output().expect("fixture child");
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
}
fn worker(root: PathBuf, case: &str) {
    let targets: Vec<String> = std::env::var(TARGETS)
        .expect("triples")
        .split(',')
        .map(str::to_owned)
        .collect();
    let selected_targets = if case == "empty" {
        vec![]
    } else if case == "multi-example" {
        vec![targets[0].clone(), targets[0].clone()]
    } else {
        targets.clone()
    };
    let unit = match case {
        "workspace-package" => BuildUnit::Library {
            package: Some("other-app".into()),
        },
        "example" | "multi-example" => BuildUnit::Example("demo".into()),
        "application" => BuildUnit::DefaultBinary,
        _ => BuildUnit::Library { package: None },
    };
    let cwd = if case == "workspace-current" {
        root.join("apps/other")
    } else {
        root.clone()
    };
    let ctx = BuilderContextBuilder::new(cwd)
        .platform(Platform::Ios {
            targets: selected_targets,
        })
        .profile(Profile::Debug)
        .target(unit)
        .output_dir(root.join("staged"))
        .build();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let builder = IosBuilder::new();
    let result = runtime.block_on(builder.build_rust(&ctx));
    let sentinel = || {
        assert_eq!(
            std::fs::read(root.join("platforms/ios/Frameworks/keep.txt"))
                .expect("preserved Frameworks"),
            b"unrelated framework asset"
        );
    };
    sentinel();
    if matches!(
        case,
        "empty"
            | "multi-example"
            | "missing-staticlib"
            | "staticlib-example-only"
            | "virtual-ambiguous"
    ) {
        let error = result.expect_err("invalid selection").to_string();
        assert!(
            error.contains(if case == "empty" {
                "at least one"
            } else if case == "multi-example" {
                "exactly one target"
            } else {
                "expected one static library"
            }),
            "{error}"
        );
        assert!(
            !PathBuf::from(std::env::var_os("FLUI_IOS_EXPECTED_TARGET").expect("target")).exists(),
            "invalid selection must not compile"
        );
        return;
    }
    let artifacts = result.expect("Cargo artifact");
    let external = PathBuf::from(std::env::var_os("FLUI_IOS_EXPECTED_TARGET").expect("target"));
    if case == "example" || case == "application" {
        assert_eq!(artifacts.rust_libs, [] as [PathBuf; 0]);
        let path = artifacts.executable.expect("example executable");
        assert!(path.is_file() && path.starts_with(&external));
    } else {
        assert!(artifacts.executable.is_none());
        assert_eq!(artifacts.rust_libs.len(), targets.len());
        let library = if matches!(case, "workspace-package" | "workspace-current") {
            "other_bridge"
        } else if case == "virtual-default" {
            "selected_bridge"
        } else {
            "custom_bridge"
        };
        for (path, triple) in artifacts.rust_libs.iter().zip(&targets) {
            assert!(
                path.is_file() && path.starts_with(external.join(triple)),
                "{}",
                path.display()
            );
            let expected = if triple.ends_with("windows-msvc") {
                format!("{library}.lib")
            } else {
                format!("lib{library}.a")
            };
            assert_eq!(path.file_name().expect("filename"), expected.as_str());
        }
        if case == "xcframework" {
            let delivered = runtime
                .block_on(builder.build_platform(&ctx, &artifacts))
                .expect("deliver native library bundle");
            assert_eq!(
                delivered.app_binary,
                ctx.output_dir.join("flui.xcframework"),
                "all variants belong in requested output directory"
            );
            assert!(delivered.app_binary.is_dir());
            let plist = Command::new("plutil")
                .args(["-convert", "json", "-o", "-"])
                .arg(delivered.app_binary.join("Info.plist"))
                .output()
                .expect("inspect XCFramework");
            assert!(plist.status.success());
            let metadata: serde_json::Value =
                serde_json::from_slice(&plist.stdout).expect("plist JSON");
            let libraries = metadata["AvailableLibraries"].as_array().expect("variants");
            assert_eq!(libraries.len(), 2);
            assert!(
                libraries
                    .iter()
                    .any(|entry| entry["SupportedPlatform"] == "ios"
                        && entry.get("SupportedPlatformVariant").is_none())
            );
            assert!(
                libraries
                    .iter()
                    .any(|entry| entry["SupportedPlatform"] == "ios"
                        && entry["SupportedPlatformVariant"] == "simulator")
            );
            let simulator = libraries
                .iter()
                .find(|entry| entry["SupportedPlatformVariant"] == "simulator")
                .expect("simulator");
            assert_eq!(
                simulator["SupportedArchitectures"]
                    .as_array()
                    .expect("arches")
                    .len(),
                targets.len() - 1
            );
            let prior = delivered.app_binary.join("previous-sentinel");
            std::fs::write(&prior, "old output").expect("old sentinel");
            let mut two = ctx.clone();
            two.platform = Platform::Ios {
                targets: targets[..2].to_vec(),
            };
            let swapped = crate::build::BuildArtifacts {
                rust_libs: vec![
                    artifacts.rust_libs[1].clone(),
                    artifacts.rust_libs[0].clone(),
                ],
                executable: None,
                package: None,
            };
            assert!(
                runtime
                    .block_on(builder.build_platform(&two, &swapped))
                    .is_err(),
                "swapped ARM64 device/simulator inputs must not validate"
            );
            assert_eq!(
                std::fs::read(&prior).expect("old bundle retained"),
                b"old output"
            );
            let rebuilt = runtime
                .block_on(builder.build_platform(&ctx, &artifacts))
                .expect("replace valid bundle");
            assert!(
                !prior.exists(),
                "successful replacement removes obsolete contents"
            );
            assert_eq!(rebuilt.app_binary, delivered.app_binary);
            let device = libraries
                .iter()
                .find(|entry| entry.get("SupportedPlatformVariant").is_none())
                .expect("device");
            // Source aliases the prior destination. Staging must read it before replacement.
            let inside = delivered
                .app_binary
                .join(device["LibraryIdentifier"].as_str().expect("id"))
                .join(device["LibraryPath"].as_str().expect("path"));
            let mut single = ctx;
            single.platform = Platform::Ios {
                targets: vec![targets[0].clone()],
            };
            let one = crate::build::BuildArtifacts {
                rust_libs: vec![inside],
                executable: None,
                package: None,
            };
            let delivered_one = runtime
                .block_on(builder.build_platform(&single, &one))
                .expect("single slice with aliased input");
            assert!(delivered_one.app_binary.is_dir());
            assert!(delivered_one.size_bytes > 0);
            sentinel();
        } else if case == "cached-failure" {
            let cached = runtime
                .block_on(builder.build_rust(&ctx))
                .expect("cached build");
            assert_eq!(cached.rust_libs, artifacts.rust_libs);
            write(
                &root,
                "src/lib.rs",
                "pub fn broken() { missing_fixture_symbol(); }\n",
            );
            assert!(
                runtime.block_on(builder.build_rust(&ctx)).is_err(),
                "stale archive is not successful compilation"
            );
            assert!(
                artifacts.rust_libs[0].is_file(),
                "stale archive remains present"
            );
            sentinel();
        }
    }
}

#[test]
fn ios_cargo_artifact_fixtures() {
    if let Some(root) = std::env::var_os(ROOT) {
        worker(PathBuf::from(root), &std::env::var(CASE).expect("case"));
        return;
    }
    let output = Command::new("rustc").arg("-vV").output().expect("rustc");
    let version = String::from_utf8(output.stdout).expect("version");
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("host");
    for case in [
        "external",
        "config",
        "cached-failure",
        "default-run",
        "workspace-package",
        "workspace-current",
        "virtual-default",
        "virtual-ambiguous",
        "missing-staticlib",
        "staticlib-example-only",
        "example",
        "application",
        "empty",
        "multi-example",
    ] {
        fixture(case, host);
    }
}

/// The iOS packager reads the declarations of the member the build
/// compiled. Beside a sibling whose table no build accepts, packaging the
/// sound member gets past its declarations to the Apple tools, which refuse
/// this stand-in executable or are absent from the host; reading what cargo
/// builds by default at the root would refuse the sibling's table first.
#[test]
fn an_ios_bundle_reads_the_declarations_of_the_built_member() {
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fixture.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"notes\", \"sibling\"]\nresolver = \"3\"\n",
    );
    for (name, declares) in [
        ("notes", "schema = 3\nurl-schemes = [\"notes\"]\n"),
        ("sibling", "schema = 99\n"),
    ] {
        write(
            root,
            &format!("{name}/Cargo.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                 [package.metadata.flui.declares]\n{declares}"
            ),
        );
        write(root, &format!("{name}/src/main.rs"), "fn main() {}\n");
    }
    let executable = root.join("built/notes");
    write(root, "built/notes", "a stand-in for the linked executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("an executable file");
    }
    let ctx = BuilderContextBuilder::new(root.to_path_buf())
        .platform(Platform::Ios {
            targets: vec!["aarch64-apple-ios".into()],
        })
        .profile(Profile::Debug)
        .output_dir(root.join("staged"))
        .build();
    let artifacts = BuildArtifacts {
        rust_libs: Vec::new(),
        executable: Some(executable),
        package: Some(BuiltPackage {
            name: "notes".into(),
            version: "0.1.0".into(),
            links_dev_dependencies: false,
            required_features: Vec::new(),
        }),
    };
    let refused = tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(IosBuilder::new().build_platform(&ctx, &artifacts))
        .expect_err("a stand-in executable is no application")
        .to_string();
    assert!(
        !refused.contains("sibling's"),
        "the sibling's declarations are not the built member's: {refused}"
    );
    assert!(
        root.join("staged").is_dir(),
        "the packager went on to its output once the declarations were read: {refused}"
    );
}
