//! An APK without Gradle: the SDK's own `build-tools` do everything a FLUI
//! app needs, whose Java classes come compiled with the crates it links.
//!
//! 1. `aapt2 link` turns `AndroidManifest.xml` into a base archive (no
//!    resources: the manifest carries no icon, the platform's default one
//!    applies), stating the package, the version and
//!    `android:extractNativeLibs="false"`, which the Android Gradle plugin
//!    adds on its own and the scaffolded manifest therefore leaves out.
//! 2. The native libraries go in as `lib/<abi>/lib<name>.so`, stored
//!    uncompressed: with `extractNativeLibs="false"` the platform maps them
//!    straight out of the archive instead of extracting a copy, which needs
//!    page alignment. The dex files the linked crates declare go in as
//!    `classes.dex`, `classes2.dex`, … (`flui-native`'s holds `FluiActivity`,
//!    ADR-0255), so no `javac` or `d8` runs.
//! 3. `zipalign -P 16` provides that alignment for 16 KB pages, which Google
//!    Play requires of 64-bit libraries (a 4 KB alignment fails to map on a
//!    16 KB device); `-P` needs build-tools 35.
//! 4. `apksigner` signs with the key `android_signing` chose: the debug key,
//!    in the keystore Android Studio and Gradle share (created with
//!    `keytool` when absent), or the release key `flui.toml` names. The
//!    intermediate archives, unsigned, are removed once the APK is signed.
//!
//! A project that grows a Java/Kotlin side keeps working: when
//! `platforms/android/gradlew` exists the builder uses Gradle instead and
//! this module is never called.

use std::ffi::OsString;
use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

use tokio::process::Command;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::build::android_signing::{self, SigningKey};
use crate::build::error::{BuildError, BuildResult};
use crate::build::util::environment::newest_version_dir_where;
use crate::build::util::process;

/// What a package states and carries, an APK and an app bundle alike.
pub(crate) struct PackageSpec<'a> {
    /// The scaffolded manifest (`platforms/android/app/src/main/AndroidManifest.xml`).
    pub(crate) manifest: &'a Path,
    /// Reverse-DNS application id; injected into the manifest for `aapt2`.
    pub(crate) package: &'a str,
    /// `(abi, path)` for every native library, e.g. `("arm64-v8a", …/libapp.so)`.
    pub(crate) native_libs: &'a [(String, PathBuf)],
    /// The dex files the linked crates declare, in the order they are
    /// numbered (`classes.dex`, `classes2.dex`, …).
    pub(crate) dex: &'a [PathBuf],
    /// The `minSdk` the package declares: FLUI's floor, or the application's
    /// when `flui.toml` raises it (ADR-0244 §10).
    pub(crate) min_sdk: u32,
    /// The `versionCode` the package declares, from `[app] version`.
    pub(crate) version_code: u32,
    /// The `versionName` the package declares, from `[app] version`.
    pub(crate) version_name: &'a str,
    /// The key the package is signed with.
    pub(crate) signing: &'a SigningKey,
    /// The application's assets, which the package carries under
    /// `assets/flui_assets/<key>` (ADR-0384 §3).
    pub(crate) assets: &'a [crate::build::assets::PackagedAsset],
    /// The resource that lists the application's languages, which the manifest
    /// names; `None` for an application that declares none.
    pub(crate) locales: Option<&'a Path>,
    /// The files of the theme the manifest names.
    pub(crate) theme: &'a [PathBuf],
}

/// What `aapt2 link` writes.
pub(super) enum LinkFormat {
    /// An APK of the binary manifest and, when the application has any, the
    /// assets staged in a directory.
    Apk { assets: Option<PathBuf> },
    /// The manifest and the resource table as protobuf files of a directory,
    /// the form an app bundle holds them in. The bundle takes the assets from
    /// the project itself.
    ProtoDirectory,
}

/// The SDK pieces the packager runs, resolved once.
pub(crate) struct BuildTools {
    aapt2: PathBuf,
    zipalign: PathBuf,
    apksigner: PathBuf,
    android_jar: PathBuf,
    /// `JAVA_HOME` for `apksigner` and `keytool`, when known.
    java_home: Option<PathBuf>,
}

/// The `targetSdk` the APK declares: FLUI's pinned one (ADR-0255 decision 7),
/// never the newest installed platform, whose behaviour changes FLUI may not
/// meet.
const TARGET_SDK: u32 = crate::build::platform_floor::ANDROID_TARGET_SDK;

/// The oldest `android.jar` the APK links against: the `targetSdk` it
/// declares, since a target above the compile SDK names behaviour the
/// linker never saw.
const MIN_COMPILE_SDK: u32 = TARGET_SDK;

// The scaffolded manifest's `configChanges` names `fontWeightAdjustment`, a
// flag from API 31.
const _: () = assert!(MIN_COMPILE_SDK >= 31);

/// The oldest build-tools whose `zipalign` takes `-P 16` (16 KB pages).
const MIN_BUILD_TOOLS: u32 = 35;

/// The `zipalign` arguments that page-align `base` into `aligned`: every
/// uncompressed library at a 16 KB boundary, every other entry at 4 bytes.
/// The alignment operand is required: without it `zipalign` prints its usage
/// and exits with 2.
fn zipalign_args(base: &Path, aligned: &Path) -> Vec<std::ffi::OsString> {
    vec![
        "-f".into(),
        "-P".into(),
        "16".into(),
        "4".into(),
        base.as_os_str().to_owned(),
        aligned.as_os_str().to_owned(),
    ]
}

impl BuildTools {
    /// The highest installed `build-tools` and `platforms` of `sdk_root`.
    pub(crate) fn locate(sdk_root: &Path, java_home: Option<PathBuf>) -> BuildResult<Self> {
        let build_tools = newest_version_dir_where(&sdk_root.join("build-tools"), |name| {
            name.split(['.', '-'])
                .next()
                .and_then(|major| major.parse::<u32>().ok())
                .is_some_and(|major| major >= MIN_BUILD_TOOLS)
        })
        .ok_or_else(|| BuildError::ToolNotFound {
            tool: format!(
                "Android build-tools {MIN_BUILD_TOOLS} or later (aapt2, zipalign, apksigner)"
            ),
            install_hint: format!("sdkmanager \"build-tools;{TARGET_SDK}.0.0\""),
        })?;
        let platform = compile_platform(&sdk_root.join("platforms"))?;
        let exe = |name: &str| {
            let candidates = if cfg!(windows) {
                vec![format!("{name}.bat"), format!("{name}.exe")]
            } else {
                vec![name.to_string()]
            };
            candidates
                .into_iter()
                .map(|file| build_tools.join(file))
                .find(|path| path.is_file())
                .ok_or_else(|| BuildError::ToolNotFound {
                    tool: format!("{name} in {}", build_tools.display()),
                    install_hint: format!("sdkmanager \"build-tools;{TARGET_SDK}.0.0\""),
                })
        };
        Ok(Self {
            aapt2: exe("aapt2")?,
            zipalign: exe("zipalign")?,
            apksigner: exe("apksigner")?,
            android_jar: platform,
            java_home,
        })
    }

    /// Build, align and sign the APK of `spec` at `output`, then remove
    /// `work_dir`, the build's own directory for the unsigned intermediates.
    pub(crate) async fn package(
        &self,
        spec: &PackageSpec<'_>,
        work_dir: &Path,
        output: &Path,
    ) -> BuildResult<()> {
        std::fs::create_dir_all(work_dir)?;
        let base = work_dir.join("base.apk");
        let aligned = work_dir.join("aligned.apk");
        // `aapt2 link -A` puts the directory's contents under the APK's
        // `assets/`, where `AAssetManager` reads them.
        let assets = (!spec.assets.is_empty()).then(|| work_dir.join("assets"));
        if let Some(assets) = &assets {
            crate::build::assets::stage(spec.assets, assets)?;
        }

        self.link(spec, work_dir, &base, &LinkFormat::Apk { assets })
            .await?;
        add_code(&base, spec.native_libs, spec.dex)?;
        process::run(Command::new(&self.zipalign).args(zipalign_args(&base, &aligned))).await?;

        self.ensure_debug_keystore(spec.signing).await?;
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut sign = Command::new(&self.apksigner);
        sign.args(sign_args(spec.signing, output, &aligned));
        if let Some(java_home) = &self.java_home {
            sign.env("JAVA_HOME", java_home);
        }
        process::run(&mut sign).await?;
        // The aligned archive is the APK without its signature: left in the
        // output directory, it is one more APK no device installs.
        std::fs::remove_dir_all(work_dir)?;
        Ok(())
    }

    /// Link the manifest of `spec` into `output` as `format`, writing the
    /// manifest `aapt2` reads in `work_dir`.
    pub(super) async fn link(
        &self,
        spec: &PackageSpec<'_>,
        work_dir: &Path,
        output: &Path,
        format: &LinkFormat,
    ) -> BuildResult<()> {
        let manifest = work_dir.join("AndroidManifest.xml");
        std::fs::write(
            &manifest,
            manifest_for_aapt2(&std::fs::read_to_string(spec.manifest)?, spec.package)?,
        )?;
        let mut link = Command::new(&self.aapt2);
        link.args(self.link_args(&manifest, output, format, spec));
        if spec.locales.is_some() || !spec.theme.is_empty() {
            let compiled = work_dir.join("resources.zip");
            let mut compile = Command::new(&self.aapt2);
            compile.args(compile_args(spec, &compiled));
            process::run(&mut compile).await?;
            link.arg(&compiled);
        }
        process::run(&mut link).await
    }

    fn link_args(
        &self,
        manifest: &Path,
        output: &Path,
        format: &LinkFormat,
        spec: &PackageSpec<'_>,
    ) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "link".into(),
            "--manifest".into(),
            manifest.as_os_str().to_owned(),
            "-I".into(),
            self.android_jar.as_os_str().to_owned(),
            "--min-sdk-version".into(),
            spec.min_sdk.to_string().into(),
            "--target-sdk-version".into(),
            TARGET_SDK.to_string().into(),
            "--version-code".into(),
            spec.version_code.to_string().into(),
            "--version-name".into(),
            spec.version_name.into(),
            "-o".into(),
            output.as_os_str().to_owned(),
        ];
        match format {
            LinkFormat::Apk { assets: None } => {}
            LinkFormat::Apk {
                assets: Some(assets),
            } => {
                args.push("-A".into());
                args.push(assets.as_os_str().to_owned());
            }
            LinkFormat::ProtoDirectory => {
                args.extend(["--proto-format".into(), "--output-to-dir".into()]);
            }
        }
        args
    }

    /// The SDK user's debug keystore, created when `key` is the debug key and
    /// no tool has made it yet.
    pub(super) async fn ensure_debug_keystore(&self, key: &SigningKey) -> BuildResult<()> {
        let SigningKey::Debug { keystore, .. } = key else {
            return Ok(());
        };
        if keystore.is_file() {
            return Ok(());
        }
        if let Some(parent) = keystore.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let keytool = match &self.java_home {
            Some(java_home) => java_home.join("bin").join("keytool"),
            None => PathBuf::from("keytool"),
        };
        crate::ui::debug(format!(
            "creating the Android debug keystore at {}",
            keystore.display()
        ));
        process::run(
            Command::new(keytool).args(android_signing::debug_keystore_creation_args(keystore)),
        )
        .await
    }
}

fn sign_args(key: &SigningKey, output: &Path, input: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["sign".into()];
    args.extend(key.apksigner_args());
    args.extend([
        "--out".into(),
        output.as_os_str().to_owned(),
        input.as_os_str().to_owned(),
    ]);
    args
}

/// Finds the byte range `(after_name, close_angle)` of the first XML start tag
/// `<tag` (followed by XML whitespace, `>`, or `/`) outside comments, CDATA,
/// and processing instructions.
fn find_xml_start_tag(xml: &str, tag: &str) -> Option<(usize, usize)> {
    let bytes = xml.as_bytes();
    let tag_bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rel = xml[i..].find('<')?;
        let lt = i + rel;
        let rest = &xml[lt..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->")?;
            i = lt + end + 3;
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>")?;
            i = lt + end + 3;
            continue;
        }
        if rest.starts_with("<?") {
            let end = rest.find("?>")?;
            i = lt + end + 2;
            continue;
        }
        let name_start = lt + 1;
        let name_end = name_start + tag_bytes.len();
        if bytes.get(name_start..name_end) == Some(tag_bytes)
            && bytes
                .get(name_end)
                .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/'))
        {
            let mut j = name_end;
            let mut quote: Option<u8> = None;
            while j < bytes.len() {
                let b = bytes[j];
                match quote {
                    Some(q) if b == q => quote = None,
                    None if b == b'"' || b == b'\'' => quote = Some(b),
                    None if b == b'>' => return Some((name_end, j)),
                    Some(_) | None => {}
                }
                j += 1;
            }
            return None;
        }
        i = lt + 1;
    }
    None
}

fn tag_has_attr(tag_attrs: &str, name: &str) -> bool {
    let bytes = tag_attrs.as_bytes();
    let name_bytes = name.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'/' | b'>')
        {
            i += 1;
        }
        if &bytes[start..i] == name_bytes {
            let mut k = i;
            while k < bytes.len() && matches!(bytes[k], b' ' | b'\t' | b'\r' | b'\n') {
                k += 1;
            }
            if bytes.get(k) == Some(&b'=') {
                return true;
            }
        }
        if i == start {
            i += 1;
        }
    }
    false
}

/// `aapt2 compile` of the resources `spec` carries, into `compiled`.
fn compile_args(spec: &PackageSpec<'_>, compiled: &Path) -> Vec<OsString> {
    let resources = spec.locales.into_iter();
    let resources = resources.chain(spec.theme.iter().map(PathBuf::as_path));
    let mut args = vec![OsString::from("compile")];
    args.extend(resources.map(|file| native_separators(file).into_os_string()));
    args.extend([OsString::from("-o"), compiled.as_os_str().to_owned()]);
    args
}

/// `path` written with this system's separator throughout: `aapt2` reads a
/// resource's type off the directory it lies in, and on Windows splits a path
/// at `\` alone.
fn native_separators(path: &Path) -> PathBuf {
    path.components().collect()
}

/// The manifest `aapt2` links: the scaffolded one with the application id
/// on the `<manifest>` tag, which the scaffolded file leaves out because
/// Gradle's `namespace` forbids it there, and
/// `android:extractNativeLibs="false"` on `<application>`, which the
/// Android Gradle plugin writes itself and warns about when the source
/// manifest states it.
///
/// # Errors
///
/// When the manifest has no `<manifest>` or `<application>` tag to state them
/// on, or already states either: the APK would carry another package or
/// extract its libraries.
fn manifest_for_aapt2(manifest: &str, package: &str) -> BuildResult<String> {
    let refused =
        |reason: &str| BuildError::invalid_config("AndroidManifest.xml", reason.to_owned());
    let (manifest_at, manifest_end) = find_xml_start_tag(manifest, "manifest")
        .ok_or_else(|| refused("has no `<manifest` tag"))?;
    let (application_at, application_end) = find_xml_start_tag(manifest, "application")
        .ok_or_else(|| refused("has no `<application` tag"))?;
    if tag_has_attr(&manifest[manifest_at..manifest_end], "package")
        || tag_has_attr(
            &manifest[application_at..application_end],
            "android:extractNativeLibs",
        )
    {
        return Err(refused(
            "states `package` or `android:extractNativeLibs`, which `flui build` writes itself",
        ));
    }
    if application_at < manifest_at {
        return Err(refused("opens `<application>` before `<manifest>`"));
    }
    Ok(format!(
        "{} package=\"{}\"{}\n        android:extractNativeLibs=\"false\"{}",
        &manifest[..manifest_at],
        crate::build::util::xml::xml_escape(package),
        &manifest[manifest_at..application_at],
        &manifest[application_at..]
    ))
}

/// The archive entry for a native library.
pub(super) fn lib_entry_name(abi: &str, lib: &Path) -> BuildResult<String> {
    let file = lib
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| BuildError::path_not_found(lib.to_path_buf(), "native library"))?;
    Ok(format!("lib/{abi}/{file}"))
}

/// The archive entry of the `index`th dex (from 0): `classes.dex`,
/// `classes2.dex`, …, the names the platform's class loader reads.
pub(super) fn dex_entry_name(index: usize) -> String {
    match index {
        0 => "classes.dex".to_owned(),
        n => format!("classes{}.dex", n + 1),
    }
}

/// Append the libraries and the dex files, numbered in their order, to the
/// archive `aapt2` produced, uncompressed: the platform reads a stored dex as
/// it reads a compressed one.
fn add_code(apk: &Path, libs: &[(String, PathBuf)], dex: &[PathBuf]) -> BuildResult<()> {
    let zip_error =
        |error: zip::result::ZipError| BuildError::Other(format!("{}: {error}", apk.display()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(apk)?;
    let mut writer = ZipWriter::new_append(file).map_err(zip_error)?;
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (abi, lib) in libs {
        writer
            .start_file(lib_entry_name(abi, lib)?, stored)
            .map_err(zip_error)?;
        std::io::copy(&mut BufReader::new(File::open(lib)?), &mut writer)?;
    }

    for (index, path) in dex.iter().enumerate() {
        writer
            .start_file(dex_entry_name(index), stored)
            .map_err(zip_error)?;
        std::io::copy(&mut BufReader::new(File::open(path)?), &mut writer)?;
    }
    let mut file = writer.finish().map_err(zip_error)?;
    file.flush()?;
    Ok(())
}

/// Entry names of an archive, for tests and `flui build android -v`.
pub(crate) fn archive_entries(apk: &Path) -> BuildResult<Vec<String>> {
    let zip_error =
        |error: zip::result::ZipError| BuildError::Other(format!("{}: {error}", apk.display()));
    let archive = ZipArchive::new(BufReader::new(File::open(apk)?)).map_err(zip_error)?;
    archive
        .file_names()
        .map(|name| name.map(String::from).map_err(zip_error))
        .collect()
}

/// `platforms/android-<N>` with the highest `N` that has an `android.jar`.
fn newest_platform(platforms: &Path) -> Option<(PathBuf, u32)> {
    let dir = newest_version_dir_where(platforms, |name| {
        name.starts_with("android-") && platforms.join(name).join("android.jar").is_file()
    })?;
    let level = platform_level(dir.file_name()?.to_str()?)?;
    Some((dir, level))
}

/// The API level of a `platforms/android-<N>` directory name (`android-36`,
/// or `android-36-ext15` for an extension level of 36).
fn platform_level(name: &str) -> Option<u32> {
    name.strip_prefix("android-")?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// The `android.jar` the APK links against: the highest installed platform,
/// which must not be below [`MIN_COMPILE_SDK`], the `targetSdk` FLUI declares.
///
/// The target stays FLUI's whatever the machine has: it names the behaviour
/// changes FLUI meets (ADR-0255 decision 7), so a build never lowers it to
/// fit an older SDK; it refuses before anything is packaged instead.
///
/// # Errors
///
/// [`BuildError::AndroidPlatformMissing`] naming the levels installed and the
/// one needed.
pub(crate) fn compile_platform(platforms: &Path) -> BuildResult<PathBuf> {
    match newest_platform(platforms) {
        Some((dir, level)) if level >= MIN_COMPILE_SDK => Ok(dir.join("android.jar")),
        _ => {
            let mut installed: Vec<u32> = std::fs::read_dir(platforms)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .filter(|entry| entry.path().join("android.jar").is_file())
                .filter_map(|entry| platform_level(entry.file_name().to_str()?))
                .collect();
            installed.sort_unstable_by(|left, right| right.cmp(left));
            installed.dedup();
            Err(BuildError::AndroidPlatformMissing {
                needed: MIN_COMPILE_SDK,
                installed,
                platforms: platforms.to_path_buf(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An SDK root holding the named `build-tools` (with the three tools) and
    /// `platforms/android-<N>` (with an `android.jar`).
    fn sdk(build_tools: &[&str], platforms: &[u32]) -> tempfile::TempDir {
        let sdk = tempfile::tempdir().expect("temp");
        for version in build_tools {
            let dir = sdk.path().join("build-tools").join(version);
            std::fs::create_dir_all(&dir).expect("build-tools");
            for tool in ["aapt2", "zipalign", "apksigner"] {
                let file = if cfg!(windows) {
                    format!("{tool}.exe")
                } else {
                    tool.to_owned()
                };
                std::fs::write(dir.join(file), b"").expect("tool");
            }
        }
        for level in platforms {
            let platform = sdk
                .path()
                .join("platforms")
                .join(format!("android-{level}"));
            std::fs::create_dir_all(&platform).expect("platform");
            std::fs::write(platform.join("android.jar"), b"").expect("android.jar");
        }
        sdk
    }

    fn the_link_declares_the_floor_and_the_pinned_target() {
        let newer = TARGET_SDK + 1;
        let sdk = sdk(&["36.0.0"], &[TARGET_SDK, newer]);
        let tools = BuildTools::locate(sdk.path(), None).expect("located");
        assert!(
            tools
                .android_jar
                .ends_with(format!("android-{newer}/android.jar")),
            "{}",
            tools.android_jar.display()
        );
        let signing = SigningKey::Debug {
            keystore: PathBuf::from("debug.keystore"),
            for_release: false,
        };
        let spec = PackageSpec {
            manifest: Path::new("AndroidManifest.xml"),
            package: "com.example.notes",
            native_libs: &[],
            dex: &[],
            min_sdk: 26,
            version_code: 10_203,
            version_name: "1.2.3-beta.1",
            signing: &signing,
            assets: &[],
            locales: None,
            theme: &[],
        };
        let args = tools.link_args(
            Path::new("AndroidManifest.xml"),
            Path::new("base.apk"),
            &LinkFormat::Apk {
                assets: Some(PathBuf::from("work/assets")),
            },
            &spec,
        );
        let target = TARGET_SDK.to_string();
        let states = |flag: &str, value: &str| {
            args.windows(2)
                .any(|pair| pair[0] == flag && pair[1] == value)
        };
        assert!(states("--min-sdk-version", "26"), "{args:?}");
        assert!(
            states("--target-sdk-version", &target),
            "the newest installed platform must not become the target: {args:?}"
        );
        assert!(
            states("--version-code", "10203") && states("--version-name", "1.2.3-beta.1"),
            "the APK declares the application's version: {args:?}"
        );
        assert!(
            states("-A", "work/assets"),
            "the APK carries the staged assets under its `assets/`: {args:?}"
        );
        // The bundle's manifest states what the APK's does, as protobuf.
        let bundled = tools.link_args(
            Path::new("AndroidManifest.xml"),
            Path::new("base.apk"),
            &LinkFormat::ProtoDirectory,
            &spec,
        );
        let shared = args.len() - ["-A", "work/assets"].len();
        assert_eq!(bundled[..shared], args[..shared]);
        assert_eq!(bundled[shared..], ["--proto-format", "--output-to-dir"]);
    }

    /// The theme the manifest names is compiled with the languages and
    /// without, each file under a path whose directory `aapt2` can read.
    #[test]
    fn the_theme_is_compiled_whatever_the_languages() {
        let signing = SigningKey::Debug {
            keystore: PathBuf::from("debug.keystore"),
            for_release: false,
        };
        let theme = [
            PathBuf::from("res/values/flui_theme.xml"),
            PathBuf::from("res/values-night/flui_theme.xml"),
        ];
        let languages = Path::new("res/xml/flui_locales.xml");
        let native = |path: &str| path.replace('/', std::path::MAIN_SEPARATOR_STR);
        for locales in [None, Some(languages)] {
            let spec = PackageSpec {
                manifest: Path::new("AndroidManifest.xml"),
                package: "com.example.notes",
                native_libs: &[],
                dex: &[],
                min_sdk: 26,
                version_code: 1,
                version_name: "1.0.0",
                signing: &signing,
                assets: &[],
                locales,
                theme: &theme,
            };
            let mut expected = vec!["compile".to_owned()];
            expected.extend(locales.map(|_| native("res/xml/flui_locales.xml")));
            expected.extend([
                native("res/values/flui_theme.xml"),
                native("res/values-night/flui_theme.xml"),
                "-o".to_owned(),
                "resources.zip".to_owned(),
            ]);
            let expected: Vec<_> = expected.into_iter().map(OsString::from).collect();
            assert_eq!(compile_args(&spec, Path::new("resources.zip")), expected);
        }
    }

    /// The manifest `aapt2` links names the package and keeps the libraries
    /// in the archive, where they are page-aligned to be mapped; a manifest
    /// that states either itself, or has nowhere to state them, is refused.
    /// The rest, a declared content provider included, passes as written.
    #[test]
    fn the_linked_manifest_maps_the_libraries_from_the_archive() {
        let scaffolded = include_str!("../../templates/android/AndroidManifest.xml");
        let linked = manifest_for_aapt2(scaffolded, "com.example.notes").expect("linked");
        let manifest_tag = linked
            .split("<manifest ")
            .nth(1)
            .and_then(|rest| rest.split('>').next())
            .expect("a <manifest> tag");
        assert!(
            manifest_tag.contains("package=\"com.example.notes\""),
            "{manifest_tag}"
        );
        let application_tag = linked
            .split("<application")
            .nth(1)
            .and_then(|rest| rest.split('>').next())
            .expect("an <application> tag");
        assert!(
            application_tag.contains("android:extractNativeLibs=\"false\"")
                && application_tag.contains("android:hasCode=\"true\""),
            "{application_tag}"
        );
        for refused in [
            scaffolded.replace(
                "<application",
                "<application android:extractNativeLibs=\"true\"",
            ),
            scaffolded.replace("<manifest ", "<manifest package=\"com.other\" "),
            scaffolded.replace("<application", "<app"),
        ] {
            assert!(
                manifest_for_aapt2(&refused, "com.example.notes").is_err(),
                "accepted {refused}"
            );
        }

        // A content provider the crates declare reaches `aapt2` as written.
        let generated = super::super::android_manifest::render(
            &super::super::android_manifest::ManifestFacts {
                label: "Notes",
                lib_name: "notes",
                application_id: super::super::android_manifest::ApplicationId::Written(
                    "com.example.notes",
                ),
                names_languages: true,
                orientation: None,
            },
            &crate::declarations::Declarations::of_table(
                "flui-system",
                "schema = 4\n[[android.providers]]\nclass = \"dev.flui.system.FluiDocuments\"\n\
                 authority = \"flui.documents\"\n",
            ),
        );
        let provider = |manifest: &str| -> String {
            let start = manifest.find("<provider").expect("a <provider> element");
            let length = manifest[start..].find("/>").expect("an empty element") + 2;
            manifest[start..start + length].to_owned()
        };
        let linked = manifest_for_aapt2(&generated, "com.example.notes").expect("linked");
        assert_eq!(provider(&linked), provider(&generated));
        assert!(
            provider(&linked).contains("com.example.notes.flui.documents"),
            "{linked}"
        );
    }

    /// The APK is signed with the key the build chose, its arguments around
    /// the input and the output.
    #[test]
    fn the_apk_is_signed_with_the_chosen_key() {
        let key = SigningKey::Release {
            keystore: PathBuf::from("upload.jks"),
            alias: "upload".to_owned(),
            key_password_env: android_signing::STORE_PASSWORD_ENV,
        };
        let args = sign_args(&key, Path::new("out.apk"), Path::new("aligned.apk"));
        let expected: Vec<OsString> = [
            "sign",
            "--ks",
            "upload.jks",
            "--ks-pass",
            "env:FLUI_ANDROID_KEYSTORE_PASSWORD",
            "--ks-key-alias",
            "upload",
            "--key-pass",
            "env:FLUI_ANDROID_KEYSTORE_PASSWORD",
            "--out",
            "out.apk",
            "aligned.apk",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        assert_eq!(args, expected);
    }

    fn a_platform_older_than_the_target_is_refused() {
        let sdk = sdk(&["36.0.0"], &[30, TARGET_SDK - 1]);
        // A directory without an `android.jar` is no installed platform.
        std::fs::create_dir_all(sdk.path().join("platforms").join("android-99"))
            .expect("an empty platform directory");
        let refusal = match BuildTools::locate(sdk.path(), None) {
            Err(error @ BuildError::AndroidPlatformMissing { .. }) => error,
            other => panic!(
                "an android.jar below targetSdk {TARGET_SDK} was accepted: {:?}",
                other.map(|tools| tools.android_jar)
            ),
        };
        let BuildError::AndroidPlatformMissing {
            needed, installed, ..
        } = &refusal
        else {
            unreachable!("matched above");
        };
        assert_eq!(
            (*needed, installed.as_slice()),
            (TARGET_SDK, [TARGET_SDK - 1, 30].as_slice())
        );
        let message = refusal.to_string();
        assert!(
            message.contains(&format!("targetSdk {TARGET_SDK}"))
                && message.contains(&format!("has android-{}, android-30", TARGET_SDK - 1))
                && message.contains(&format!("platforms;android-{TARGET_SDK}")),
            "{message}"
        );
        let empty = tempfile::tempdir().expect("an SDK without platforms");
        assert!(
            compile_platform(&empty.path().join("platforms"))
                .is_err_and(|error| error.to_string().contains("has no platform")),
            "no platform at all"
        );
    }

    fn build_tools_without_16_kb_zipalign_are_refused() {
        let sdk = sdk(&["34.0.0", "30.0.3"], &[TARGET_SDK]);
        let Err(BuildError::ToolNotFound { tool, .. }) = BuildTools::locate(sdk.path(), None)
        else {
            panic!("build-tools 34, whose zipalign has no -P, were accepted");
        };
        assert!(tool.contains("build-tools 35 or later"), "{tool}");
    }

    fn libraries_are_aligned_for_16_kb_pages() {
        let args = zipalign_args(Path::new("base.apk"), Path::new("aligned.apk"));
        assert_eq!(args, ["-f", "-P", "16", "4", "base.apk", "aligned.apk"]);
    }

    #[test]
    fn the_apk_meets_the_store_levels() {
        crate::test_cases::run_cases(&[
            (
                "the link declares the floor and the pinned target",
                the_link_declares_the_floor_and_the_pinned_target,
            ),
            (
                "a platform older than the target is refused",
                a_platform_older_than_the_target_is_refused,
            ),
            (
                "build-tools without 16 KB zipalign are refused",
                build_tools_without_16_kb_zipalign_are_refused,
            ),
            (
                "libraries are aligned for 16 KB pages",
                libraries_are_aligned_for_16_kb_pages,
            ),
        ]);
    }

    /// The libraries go in stored under their ABI, and each declared dex
    /// under the name the class loader reads, in order.
    #[test]
    fn libraries_and_dex_files_are_appended_where_the_platform_reads_them() {
        let dir = tempfile::tempdir().expect("temp");
        let apk = dir.path().join("base.apk");
        {
            let mut writer = ZipWriter::new(File::create(&apk).expect("apk"));
            writer
                .start_file("AndroidManifest.xml", SimpleFileOptions::default())
                .expect("entry");
            writer.write_all(b"<manifest/>").expect("write");
            writer.finish().expect("finish");
        }
        let lib = dir.path().join("libapp.so");
        std::fs::write(&lib, b"\x7fELF").expect("lib");
        let first = dir.path().join("first.dex");
        std::fs::write(&first, b"dex\n035\0first").expect("dex");
        let second = dir.path().join("second.dex");
        std::fs::write(&second, b"dex\n035\0second").expect("dex");
        add_code(&apk, &[("arm64-v8a".into(), lib)], &[first, second]).expect("append");
        let mut names = archive_entries(&apk).expect("entries");
        names.sort();
        assert_eq!(
            names,
            [
                "AndroidManifest.xml",
                "classes.dex",
                "classes2.dex",
                "lib/arm64-v8a/libapp.so"
            ]
        );
        let mut archive = ZipArchive::new(File::open(&apk).expect("open")).expect("zip");
        let entry = archive
            .by_name("lib/arm64-v8a/libapp.so")
            .expect("lib entry");
        assert_eq!(entry.compression(), CompressionMethod::Stored);
        drop(entry);
        let mut contents = Vec::new();
        std::io::Read::read_to_end(
            &mut archive.by_name("classes2.dex").expect("the second dex"),
            &mut contents,
        )
        .expect("read");
        assert_eq!(contents, b"dex\n035\0second");
    }

    #[test]
    fn manifest_for_aapt2_handles_multiline_manifest_and_ignores_comments() {
        let manifest = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- <manifest package="com.ignored.comment" android:extractNativeLibs="true"> -->
<manifest
    xmlns:android="http://schemas.android.com/apk/res/android">
    <application
        android:label="App"/>
</manifest>"#;
        let out = manifest_for_aapt2(manifest, "com.example.app").expect("valid manifest");
        assert!(
            out.contains("<manifest package=\"com.example.app\""),
            "package must be injected on the real <manifest> tag: {out}"
        );
        assert!(
            out.contains("<application\n        android:extractNativeLibs=\"false\""),
            "extractNativeLibs must be injected on <application>: {out}"
        );
    }
}
