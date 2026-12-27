//! Integration tests for `flui platform` command.
//!
//! Tests the platform list subcommand and validates output.
//! Note: cliclack writes all interactive output to stderr.

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use tempfile::TempDir;

/// Get a command for the `flui` binary. The project's own Cargo
/// configuration decides its target-dir, not one the test run inherits.
fn flui() -> Command {
    let mut command = cargo_bin_cmd!("flui");
    command
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR");
    command
}

/// A temp dir with a `flui.toml` that already targets `android`, so
/// `platform remove android` has something to remove.
fn project_with_android_configured() -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::write(
        tmp.path().join("flui.toml"),
        "[app]\nname = \"test-app\"\nversion = \"0.1.0\"\nid = \"com.example.test_app\"\n\
         [build]\ntarget_platforms = [\"android\"]\n",
    )
    .expect("write flui.toml");
    tmp
}

#[test]
fn platform_remove_with_yes_skips_the_prompt_and_updates_the_config() {
    let tmp = project_with_android_configured();

    flui()
        .current_dir(tmp.path())
        .args(["platform", "remove", "android", "--yes"])
        .assert()
        .success();

    let config = std::fs::read_to_string(tmp.path().join("flui.toml")).expect("read flui.toml");
    assert!(
        !config.contains("android"),
        "android should be removed from target_platforms: {config}"
    );
}

/// The configuration changes the generated Activity declares it handles, so
/// Android reports each as `ConfigChanged` instead of recreating the Activity
/// and restarting `android_main`. The host reads again what it takes from
/// them (window size and insets, displays and density, night mode, text
/// sizing, bold text, languages and preferences); keyboard and navigation devices only
/// deliver input, and attaching one must not restart the app. The rest stay
/// undeclared until the host follows them, and each joins this list with the
/// read it needs: `mcc`, `mnc`, `touchscreen`, `colorMode` and
/// `grammaticalGender` are read by nothing yet.
const HANDLED_CONFIG_CHANGES: &[&str] = &[
    "density",
    "fontScale",
    "fontWeightAdjustment",
    "keyboard",
    "keyboardHidden",
    "layoutDirection",
    "locale",
    "navigation",
    "orientation",
    "screenLayout",
    "screenSize",
    "smallestScreenSize",
    "uiMode",
];

/// Both packaging paths, Gradle's and the SDK build-tools', read this one
/// manifest, so it is where the declared set is pinned.
#[test]
fn the_android_activity_handles_the_configuration_changes_the_host_follows() {
    let tmp = TempDir::new().expect("temp dir");
    flui()
        .args([
            "create",
            "config-changes",
            "--org",
            "com.test",
            "--template",
            "empty",
            "--platforms",
            "android",
            "--no-check",
        ])
        .arg("--path")
        .arg(tmp.path())
        .assert()
        .success();
    let manifest = std::fs::read_to_string(
        tmp.path()
            .join("config-changes/platforms/android/app/src/main/AndroidManifest.xml"),
    )
    .expect("generated Android manifest");

    let (_, attribute) = manifest
        .split_once("android:configChanges=\"")
        .expect("the Activity declares configChanges");
    let (declared, _) = attribute.split_once('"').expect("a closed attribute");
    let mut declared: Vec<&str> = declared.split('|').collect();
    declared.sort_unstable();
    assert_eq!(declared, HANDLED_CONFIG_CHANGES);
}

/// A project created with every platform, inside its own git repository.
fn project_with_every_platform() -> (TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().expect("temp dir");
    flui()
        .args([
            "create",
            "all-platforms",
            "--org",
            "com.test",
            "--template",
            "empty",
            "--platforms",
            "android,ios,web,windows,linux,macos",
            "--no-check",
        ])
        .arg("--path")
        .arg(tmp.path())
        .assert()
        .success();
    let project = tmp.path().join("all-platforms");
    if !project.join(".git").exists() {
        let status = std::process::Command::new("git")
            .arg("init")
            .arg("--quiet")
            .current_dir(&project)
            .status()
            .expect("run git init");
        assert!(status.success(), "git init failed");
    }
    (tmp, project)
}

/// Whether the project's `.gitignore` files ignore `rel_path`.
fn git_ignores(project: &std::path::Path, rel_path: &str) -> bool {
    let status = std::process::Command::new("git")
        .args(["check-ignore", "--quiet", "--no-index", rel_path])
        .current_dir(project)
        .status()
        .expect("run git check-ignore");
    match status.code() {
        Some(0) => true,
        Some(1) => false,
        _ => panic!("git check-ignore failed on {rel_path}: {status}"),
    }
}

/// What a platform build writes under `platforms/`: Gradle's cache, its
/// root-project and `app` module outputs (the module one holds the APK
/// `flui build android` copies out), the native libraries the builder
/// copies in before Gradle runs, xcodebuild's output, and each build's
/// deliverables under `<target-dir>/flui-out/<project>/<platform>`.
const BUILD_OUTPUTS: &[&str] = &[
    "platforms/android/.gradle/8.9/checksums/checksums.lock",
    "platforms/android/build/reports/problems/problems-report.html",
    "platforms/android/app/build/outputs/apk/debug/app-debug.apk",
    "platforms/android/app/src/main/jniLibs/arm64-v8a/liball_platforms.so",
    "platforms/ios/build/Debug/iphoneos/flui.app/Info.plist",
    "target/flui-out/all-platforms/android/all-platforms-debug.apk",
    "target/flui-out/all-platforms/ios/flui.app/Info.plist",
    "target/flui-out/all-platforms/web/pkg/0123456789abcdef/app_bg.wasm",
    "target/flui-out/all-platforms/web/index.html",
    "target/flui-out/all-platforms/desktop/all-platforms.exe",
];

/// Scaffolded or user-added source the builds read, which must stay
/// tracked: the Gradle wrapper's presence is what makes
/// `flui build android` package through Gradle instead of the SDK's
/// build-tools.
const SOURCES: &[&str] = &[
    "platforms/android/gradlew",
    "platforms/android/gradlew.bat",
    "platforms/android/gradle/wrapper/gradle-wrapper.jar",
    "platforms/android/gradle/wrapper/gradle-wrapper.properties",
    "platforms/android/build.gradle.kts",
    "platforms/android/app/build.gradle.kts",
    "platforms/android/app/src/main/AndroidManifest.xml",
    "platforms/ios/README.md",
    "platforms/web/manifest.json",
    "platforms/web/icons/icon-192.png",
    "platforms/windows/.gitignore",
    "platforms/linux/.gitignore",
    "platforms/macos/.gitignore",
];

#[test]
fn scaffolded_platforms_ignore_and_clean_what_builds_write() {
    let (_tmp, project) = project_with_every_platform();
    let android = std::fs::read_to_string(project.join("platforms/android/app/build.gradle.kts"))
        .expect("generated Android configuration");
    assert!(
        android.contains("minSdk = providers.gradleProperty(\"flui.minSdk\").get().toInt()"),
        "the build script reads the floor flui.toml states, never a literal"
    );
    let properties = std::fs::read_to_string(project.join("platforms/android/gradle.properties"))
        .expect("generated Gradle properties");
    assert!(
        properties.lines().any(|line| line == "flui.minSdk=23"),
        "Android safe-area capture requires API 23"
    );
    assert!(
        android.contains("applicationId = providers.gradleProperty(\"flui.applicationId\").get()")
            && properties
                .lines()
                .any(|line| line == "flui.applicationId=com.test.all_platforms"),
        "the build script reads the package flui.toml's `[app] id` gives, never a literal"
    );

    let wrongly_tracked: Vec<_> = BUILD_OUTPUTS
        .iter()
        .filter(|path| !git_ignores(&project, path))
        .collect();
    assert!(
        wrongly_tracked.is_empty(),
        "build outputs the scaffolded .gitignore files track: {wrongly_tracked:?}"
    );
    // The keys `[signing.android]` and `[signing.windows]` name stay out of
    // git wherever the project keeps them.
    let tracked_keys: Vec<_> = ["keys/release.jks", "release.keystore", "keys/example.pfx"]
        .into_iter()
        .filter(|path| !git_ignores(&project, path))
        .collect();
    assert!(
        tracked_keys.is_empty(),
        "signing keys the scaffolded .gitignore files track: {tracked_keys:?}"
    );
    let wrongly_ignored: Vec<_> = SOURCES
        .iter()
        .filter(|path| git_ignores(&project, path))
        .collect();
    assert!(
        wrongly_ignored.is_empty(),
        "sources the scaffolded .gitignore files ignore: {wrongly_ignored:?}"
    );

    for path in BUILD_OUTPUTS {
        let path = project.join(path);
        std::fs::create_dir_all(path.parent().expect("output has a parent"))
            .expect("create output dir");
        std::fs::write(&path, b"").expect("write output");
    }
    for platform in ["android", "ios", "web", "desktop"] {
        flui()
            .current_dir(&project)
            .args(["clean", "--platform", platform])
            .assert()
            .success();
    }
    let left: Vec<_> = BUILD_OUTPUTS
        .iter()
        .filter(|path| project.join(path).exists())
        .collect();
    assert!(left.is_empty(), "`flui clean` left build outputs: {left:?}");
}

/// The build outputs live in the target-dir cargo reports for the project
/// (here one `.cargo/config.toml` moves beside it, shared with another
/// project), under the project's own name: a clean removes this project's
/// outputs there, not the other project's, and not a `target/` cargo never
/// uses.
#[test]
fn clean_follows_cargos_target_dir_and_keeps_other_projects_outputs() {
    let (tmp, project) = project_with_every_platform();
    std::fs::create_dir_all(project.join(".cargo")).expect(".cargo");
    std::fs::write(
        project.join(".cargo/config.toml"),
        "[build]\ntarget-dir = \"../shared-target\"\n",
    )
    .expect("config.toml");
    let shared = tmp.path().join("shared-target/flui-out");
    let ours = shared.join("all-platforms/web/index.html");
    let theirs = shared.join("other-app/web/index.html");
    let unused = project.join("target/flui-out/all-platforms/web/index.html");
    for path in [&ours, &theirs, &unused] {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("output dir");
        std::fs::write(path, b"").expect("output");
    }

    flui()
        .current_dir(&project)
        .args(["clean", "--platform", "web"])
        .assert()
        .success();

    assert!(
        !ours.exists(),
        "the project's output in the shared target-dir survived"
    );
    assert!(theirs.exists(), "clean removed another project's output");
    assert!(
        unused.exists(),
        "clean looked in a target/ cargo does not use"
    );
}

/// `flui build android` reads the Gradle APK from Gradle's default module
/// build directory, `app/build/outputs/apk/<profile>`; a scaffolded build
/// script that relocates `buildDirectory` sends the APK where neither the
/// builder, the `.gitignore` nor `flui clean` looks.
#[test]
fn scaffolded_android_gradle_keeps_the_default_build_directory() {
    let (_tmp, project) = project_with_every_platform();
    for script in [
        "build.gradle.kts",
        "app/build.gradle.kts",
        "settings.gradle.kts",
    ] {
        let text = std::fs::read_to_string(project.join("platforms/android").join(script))
            .unwrap_or_else(|error| panic!("read {script}: {error}"));
        assert!(
            !text.contains("buildDirectory.value") && !text.contains("buildDir ="),
            "platforms/android/{script} relocates Gradle's build directory:\n{text}"
        );
    }
}

/// `flui platform` changes its one list in `flui.toml`. The rest of the file is the developer's:
/// comments, layout, and the tables and keys this CLI does not read. Taking back what was added
/// gives the file as it was.
#[test]
fn platform_add_and_remove_change_only_the_list_of_platforms() {
    const APP: &str = "# Our app.\n[app]\nname = \"test-app\"   # the crate\nversion = \"0.1.0\"\n\
                       id = \"com.example.test_app\"\nowner = \"team-a\"\n\n";
    const REST: &str = "\n[tool.mine]\nkey = 1\n\n# [[fonts]]\n# family = \"Inter\"\n";
    let cases = [
        (
            "one line",
            "[build]\n# Where we ship.\ntarget_platforms = [\"linux\"] # for now\n",
            "[build]\n# Where we ship.\ntarget_platforms = [\"linux\", \"windows\", \"macos\"] # for now\n",
        ),
        (
            "a line each",
            "[build]\ntarget_platforms = [\n    \"linux\", # CI\n    \"web\"\n]\n",
            "[build]\ntarget_platforms = [\n    \"linux\", # CI\n    \"web\",\n    \"windows\",\n    \"macos\"\n]\n",
        ),
        (
            "an inline table",
            "build = { target_platforms = [\"linux\"] }\n",
            "build = { target_platforms = [\"linux\", \"windows\", \"macos\"] }\n",
        ),
    ];
    for (case, before, after) in cases {
        let tmp = TempDir::new().expect("temp dir");
        let path = tmp.path().join("flui.toml");
        // A root key stands above the first table.
        let whole = |build: &str| match build.strip_prefix("[build]") {
            Some(_) => format!("{APP}{build}{REST}"),
            None => format!("{build}{APP}{REST}"),
        };
        std::fs::write(&path, whole(before)).expect("write flui.toml");
        let platform = |args: &[&str]| {
            flui()
                .current_dir(tmp.path())
                .arg("platform")
                .args(args)
                .assert()
                .success();
            std::fs::read_to_string(&path).expect("read flui.toml")
        };

        assert_eq!(
            platform(&["add", "windows", "linux", "macos", "windows"]),
            whole(after),
            "{case}"
        );
        platform(&["remove", "macos", "--yes"]);
        assert_eq!(
            platform(&["remove", "windows", "--yes"]),
            whole(before),
            "{case}"
        );
    }
}

/// A `flui.toml` with no `[build]` declares no platforms, and gets the table with the first one.
#[test]
fn platform_add_declares_the_first_platform_of_a_project() {
    let tmp = TempDir::new().expect("temp dir");
    let path = tmp.path().join("flui.toml");
    let app = "[app]\nname = \"test-app\"\nversion = \"0.1.0\"\nid = \"com.example.test_app\"\n";
    std::fs::write(&path, app).expect("write flui.toml");
    flui()
        .current_dir(tmp.path())
        .args(["platform", "add", "windows"])
        .assert()
        .success();
    assert_eq!(
        std::fs::read_to_string(&path).expect("read flui.toml"),
        format!("{app}\n[build]\ntarget_platforms = [\"windows\"]\n")
    );
}
