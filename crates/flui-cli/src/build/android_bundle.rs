//! An Android App Bundle (`.aab`) without Gradle: the upload Google Play takes
//! and splits into one APK per device.
//!
//! A bundle is a ZIP archive of one directory per module, whose manifest and
//! resource table are protobuf, signed as a JAR
//! ([format](https://developer.android.com/guide/app-bundle/app-bundle-format)).
//! A FLUI application is one module, `base`, so `flui build` writes the
//! archive itself, and a project needs no `bundletool`:
//!
//! 1. `aapt2 link --proto-format` writes the manifest and the resource table
//!    from the same manifest, version and SDK levels as the APK's.
//! 2. The libraries, the dex files and the assets go in under `base/`, deflated:
//!    Play stores the libraries uncompressed in the APKs it makes, so the
//!    compression only shortens the upload.
//! 3. `BundleConfig.pb` asks for 16 KB alignment of those stored libraries, and
//!    `base/native.pb` names the ABI of each library directory, by which Play
//!    gives a device its own ABI's libraries alone.
//! 4. The JDK's `jarsigner` signs with the key the APK is signed with:
//!    `apksigner` takes no bundle.
//!
//! The two messages are written field by field ([`Message`]), after Google's
//! schemas (`config.proto`, `files.proto` and `targeting.proto` of
//! [bundletool](https://github.com/google/bundletool)).
//! `the_messages_are_the_bytes_bundletool_writes` holds them to the bytes
//! `bundletool build-bundle` writes for the same module.

use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::build::android_package::{
    BuildTools, LinkFormat, PackageSpec, dex_entry_name, lib_entry_name,
};
use crate::build::error::{BuildError, BuildResult};
use crate::build::toolchain::process;

/// The `bundletool` whose behaviour the bundle asks for: Play turns each
/// behaviour change on by the version a bundle states, so this moves only with
/// a run of that `bundletool` over the bundle (`store-packages.yml`).
const BUNDLETOOL_VERSION: &str = "1.18.3";

/// The one module of the bundle, which every application has.
const MODULE: &str = "base";

/// How long `jarsigner` may take to sign the bundle.
const SIGN_DEADLINE: Duration = Duration::from_secs(300);

/// The JDK tool that signs a bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Jarsigner(PathBuf);

impl Jarsigner {
    /// `jarsigner` of the JDK at `java_home`, else the one on `PATH`.
    ///
    /// # Errors
    ///
    /// [`BuildError::ToolNotFound`] when there is neither: a JRE, which is
    /// enough for `apksigner`, has none.
    pub(crate) fn locate(java_home: Option<&Path>) -> BuildResult<Self> {
        let file = format!("jarsigner{}", std::env::consts::EXE_SUFFIX);
        java_home
            .map(|java_home| java_home.join("bin").join(file))
            .filter(|path| path.is_file())
            .or_else(|| which::which("jarsigner").ok())
            .map(Self)
            .ok_or_else(|| BuildError::ToolNotFound {
                tool: "jarsigner (signs the app bundle)".to_owned(),
                install_hint: "a JDK 17+, not a JRE, with JAVA_HOME naming it".to_owned(),
            })
    }
}

impl BuildTools {
    /// Write the bundle of `spec`, sign it with `jarsigner` and move it to
    /// `output`. `work_dir` is the build's own and is removed with the
    /// unsigned bundle in it, so an `output` is always a signed one: a failed
    /// build leaves an earlier bundle as it was.
    pub(crate) async fn bundle(
        &self,
        spec: &PackageSpec<'_>,
        jarsigner: &Jarsigner,
        work_dir: &Path,
        output: &Path,
    ) -> BuildResult<()> {
        // A link writes into the directory without emptying it.
        if work_dir.exists() {
            std::fs::remove_dir_all(work_dir)?;
        }
        let linked = work_dir.join("linked");
        std::fs::create_dir_all(&linked)?;
        self.link(spec, work_dir, &linked, &LinkFormat::ProtoDirectory)
            .await?;
        let unsigned = work_dir.join("unsigned.aab");
        write_bundle(&linked, spec, &unsigned)?;

        self.ensure_debug_keystore(spec.signing).await?;
        let signed = work_dir.join("signed.aab");
        let args = spec.signing.jarsigner_args(&unsigned, &signed);
        process::run_captured(
            &jarsigner.0,
            &args,
            &process::rendered(&jarsigner.0, &args),
            None,
            SIGN_DEADLINE,
        )?;
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(&signed, output)?;
        std::fs::remove_dir_all(work_dir)?;
        Ok(())
    }
}

/// The resource files `aapt2` linked into `linked`, each by its path there
/// (`res/mipmap-mdpi-v4/icon.png`), in one order whatever the file system's.
/// What a `values` file states is in the resource table alone.
fn linked_resources(linked: &Path) -> BuildResult<Vec<String>> {
    let mut resources = Vec::new();
    let directories = match std::fs::read_dir(linked.join("res")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(resources),
        directories => directories?,
    };
    for directory in directories {
        let directory = directory?;
        for file in std::fs::read_dir(directory.path())? {
            let names = [directory.file_name(), file?.file_name()];
            let [directory, file] = names.each_ref().map(|name| name.to_string_lossy());
            resources.push(format!("res/{directory}/{file}"));
        }
    }
    resources.sort_unstable();
    Ok(resources)
}

/// Write the unsigned bundle of `spec` at `output`, its manifest and resource
/// table read from the directory `aapt2` linked them into.
fn write_bundle(linked: &Path, spec: &PackageSpec<'_>, output: &Path) -> BuildResult<()> {
    let mut bundle = BundleWriter::create(output)?;
    bundle.message("BundleConfig.pb", &bundle_config())?;
    bundle.file(
        &format!("{MODULE}/manifest/AndroidManifest.xml"),
        &linked.join("AndroidManifest.xml"),
    )?;
    bundle.file(
        &format!("{MODULE}/resources.pb"),
        &linked.join("resources.pb"),
    )?;
    for resource in linked_resources(linked)? {
        bundle.file(&format!("{MODULE}/{resource}"), &linked.join(&resource))?;
    }
    bundle.message(
        &format!("{MODULE}/native.pb"),
        &native_libraries(spec.native_libs.iter().map(|(abi, _)| abi.as_str()))?,
    )?;
    for (index, dex) in spec.dex.iter().enumerate() {
        bundle.file(&format!("{MODULE}/dex/{}", dex_entry_name(index)), dex)?;
    }
    for (abi, library) in spec.native_libs {
        let entry = lib_entry_name(abi, library)?;
        bundle.file(&format!("{MODULE}/{entry}"), library)?;
    }
    for asset in spec.assets {
        bundle.file(
            &format!(
                "{MODULE}/assets/{}/{}",
                crate::build::assets::PACKAGE_DIR,
                asset.key
            ),
            &asset.source,
        )?;
    }
    bundle.finish()
}

/// The archive under construction, whose refusals name it.
struct BundleWriter<'a> {
    path: &'a Path,
    zip: ZipWriter<File>,
}

impl<'a> BundleWriter<'a> {
    fn create(path: &'a Path) -> BuildResult<Self> {
        Ok(Self {
            path,
            zip: ZipWriter::new(File::create(path)?),
        })
    }

    fn start(&mut self, entry: &str) -> BuildResult<()> {
        self.zip
            .start_file(
                entry,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .map_err(|error| zip_error(self.path, &error))
    }

    fn message(&mut self, entry: &str, message: &Message) -> BuildResult<()> {
        self.start(entry)?;
        self.zip.write_all(&message.0)?;
        Ok(())
    }

    fn file(&mut self, entry: &str, source: &Path) -> BuildResult<()> {
        let source_file = File::open(source)
            .map_err(|_| BuildError::path_not_found(source.to_path_buf(), entry.to_owned()))?;
        self.start(entry)?;
        std::io::copy(&mut BufReader::new(source_file), &mut self.zip)?;
        Ok(())
    }

    fn finish(self) -> BuildResult<()> {
        self.zip
            .finish()
            .map_err(|error| zip_error(self.path, &error))?
            .flush()?;
        Ok(())
    }
}

fn zip_error(archive: &Path, error: &zip::result::ZipError) -> BuildError {
    BuildError::Other(format!("{}: {error}", archive.display()))
}

/// Whether the bundle at `path` carries a JAR signature, which the Android
/// Gradle plugin leaves out of a bundle whose build type names no signing
/// config, under the same file name.
pub(super) fn is_signed(path: &Path) -> BuildResult<bool> {
    let archive = ZipArchive::new(BufReader::new(File::open(path)?))
        .map_err(|error| zip_error(path, &error))?;
    let mut signed = false;
    for name in archive.file_names() {
        let name = name.map_err(|error| zip_error(path, &error))?;
        signed |= name
            .strip_prefix("META-INF/")
            .is_some_and(|file| file.to_ascii_uppercase().ends_with(".SF"));
    }
    Ok(signed)
}

/// `BundleConfig.pb`: the `bundletool` version and, under
/// `optimizations.uncompress_native_libraries`, the libraries stored
/// uncompressed at a 16 KB alignment.
fn bundle_config() -> Message {
    /// `UncompressNativeLibraries.PageAlignment`.
    const PAGE_ALIGNMENT_16K: u64 = 2;
    let native_libraries = Message::default()
        .varint(1, u64::from(true))
        .varint(2, PAGE_ALIGNMENT_16K);
    Message::default()
        .message(
            1,
            &Message::default().bytes(2, BUNDLETOOL_VERSION.as_bytes()),
        )
        .message(2, &Message::default().message(2, &native_libraries))
}

/// `native.pb`: each ABI's library directory and the ABI it targets, once for
/// an ABI with several libraries.
///
/// # Errors
///
/// When Play's schema names no such ABI.
fn native_libraries<'a>(abis: impl Iterator<Item = &'a str>) -> BuildResult<Message> {
    let mut directories = Vec::<&str>::new();
    let mut message = Message::default();
    for abi in abis {
        if directories.contains(&abi) {
            continue;
        }
        directories.push(abi);
        let alias = abi_alias(abi).ok_or_else(|| {
            BuildError::invalid_config("--abi", format!("an app bundle has no ABI {abi:?}"))
        })?;
        let targeting = Message::default().message(1, &Message::default().varint(1, alias));
        message = message.message(
            1,
            &Message::default()
                .bytes(1, format!("lib/{abi}").as_bytes())
                .message(2, &targeting),
        );
    }
    Ok(message)
}

/// `Abi.AbiAlias` of an ABI directory's name.
fn abi_alias(abi: &str) -> Option<u64> {
    match abi {
        "armeabi-v7a" => Some(2),
        "arm64-v8a" => Some(3),
        "x86" => Some(4),
        "x86_64" => Some(5),
        _ => None,
    }
}

/// A protobuf message in the wire format, one field appended at a time.
#[derive(Debug, Default, PartialEq, Eq)]
struct Message(Vec<u8>);

impl Message {
    /// A `bool`, enum or integer field.
    fn varint(mut self, field: u64, value: u64) -> Self {
        self.push_varint(field << 3);
        self.push_varint(value);
        self
    }

    /// A `string` or `bytes` field.
    fn bytes(mut self, field: u64, value: &[u8]) -> Self {
        /// The wire type of a length-delimited field.
        const LENGTH_DELIMITED: u64 = 2;
        self.push_varint(field << 3 | LENGTH_DELIMITED);
        self.push_varint(value.len() as u64);
        self.0.extend_from_slice(value);
        self
    }

    /// A field holding another message.
    fn message(self, field: u64, value: &Self) -> Self {
        self.bytes(field, &value.0)
    }

    /// Seven bits a byte, the lowest first, the high bit set on all but the
    /// last.
    fn push_varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.0.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::android_signing::SigningKey;
    use crate::build::assets::PackagedAsset;

    /// The oracle is `bundletool` 1.18.3: the bytes below are the
    /// `BundleConfig.pb` and `base/native.pb` its `build-bundle` wrote for a
    /// module with one library per ABI and a `BundleConfig.json` asking for
    /// `PAGE_ALIGNMENT_16K`.
    #[test]
    fn the_messages_are_the_bytes_bundletool_writes() {
        assert_eq!(
            bundle_config().0,
            b"\x0a\x08\x12\x061.18.3\x12\x06\x12\x04\x08\x01\x10\x02"
        );
        let abis = ["armeabi-v7a", "arm64-v8a", "x86", "x86_64"];
        assert_eq!(
            native_libraries(abis.into_iter()).expect("known ABIs").0,
            b"\x0a\x17\x0a\x0flib/armeabi-v7a\x12\x04\x0a\x02\x08\x02\
              \x0a\x15\x0a\x0dlib/arm64-v8a\x12\x04\x0a\x02\x08\x03\
              \x0a\x0f\x0a\x07lib/x86\x12\x04\x0a\x02\x08\x04\
              \x0a\x12\x0a\x0alib/x86_64\x12\x04\x0a\x02\x08\x05"
        );
    }

    /// Seven bits to a byte: the last value of one byte, the first of two, and
    /// each bit of the low seven.
    #[test]
    fn an_integer_takes_a_byte_for_each_seven_bits() {
        for (value, bytes) in [
            (0, &[0x00][..]),
            (0x7f, &[0x7f]),
            (0x80, &[0x80, 0x01]),
            (0xff, &[0xff, 0x01]),
            (300, &[0xac, 0x02]),
        ] {
            assert_eq!(Message::default().varint(1, value).0[1..], *bytes);
        }
    }

    /// A length past 127 takes two bytes, the low seven bits first.
    #[test]
    fn a_long_field_states_its_length_in_two_bytes() {
        let message = Message::default().bytes(1, &[0xab; 300]);
        assert_eq!(message.0[..3], [0x0a, 0xac, 0x02]);
        assert_eq!(message.0.len(), 303);
    }

    /// Every ABI `flui build --abi` takes has a name in the bundle's schema,
    /// and an ABI with two libraries is one directory.
    #[test]
    fn each_abi_is_named_once() {
        let abis = crate::build::android::ABIS;
        let once = native_libraries(abis.into_iter()).expect("every ABI has an alias");
        let twice =
            native_libraries(abis.into_iter().flat_map(|abi| [abi; 2])).expect("the same ABIs");
        assert_eq!(once, twice);
        assert!(native_libraries(["mips"].into_iter()).is_err());
    }

    /// A project's parts of a package, in `dir`: one library for each of two
    /// ABIs, two dex files and an asset.
    struct Parts {
        native_libs: Vec<(String, PathBuf)>,
        dex: Vec<PathBuf>,
        assets: Vec<PackagedAsset>,
        resources: Vec<PathBuf>,
        manifest: PathBuf,
        signing: SigningKey,
    }

    impl Parts {
        fn in_dir(dir: &Path) -> Self {
            let file = |name: &str, contents: &str| {
                let path = dir.join(name);
                std::fs::create_dir_all(path.parent().expect("a parent")).expect("directory");
                std::fs::write(&path, contents).expect("file");
                path
            };
            Self {
                native_libs: ["arm64-v8a", "x86_64"]
                    .map(|abi| {
                        let library = file(&format!("{abi}/libnotes.so"), &abi.repeat(200));
                        (abi.to_owned(), library)
                    })
                    .to_vec(),
                dex: vec![file("first.dex", "first"), file("second.dex", "second")],
                assets: vec![PackagedAsset {
                    key: "assets/data/hello.txt".to_owned(),
                    source: file("hello.txt", "hello"),
                }],
                resources: vec![file("flui_locales.xml", "languages")],
                manifest: file(
                    "AndroidManifest.xml",
                    include_str!("../../templates/android/AndroidManifest.xml"),
                ),
                signing: SigningKey::Debug {
                    keystore: file("debug.keystore", "keystore"),
                    for_release: false,
                },
            }
        }

        fn spec(&self) -> PackageSpec<'_> {
            PackageSpec {
                manifest: &self.manifest,
                package: "com.example.notes",
                native_libs: &self.native_libs,
                dex: &self.dex,
                min_sdk: 26,
                version_code: 10_203,
                version_name: "1.2.3",
                signing: &self.signing,
                assets: &self.assets,
                resources: &self.resources,
            }
        }
    }

    /// The bundle holds each part where the format puts it, which is not where
    /// an APK does: the manifest and the dex files in directories of their own.
    /// Everything is deflated, the libraries included.
    #[test]
    fn a_bundle_holds_each_part_where_the_format_puts_it() {
        let dir = tempfile::tempdir().expect("temp");
        let parts = Parts::in_dir(dir.path());
        let linked = dir.path().join("linked");
        std::fs::create_dir_all(&linked).expect("linked");
        std::fs::write(linked.join("AndroidManifest.xml"), "proto manifest").expect("manifest");
        std::fs::write(linked.join("resources.pb"), "proto table").expect("table");
        std::fs::create_dir_all(linked.join("res/xml")).expect("resources");
        std::fs::write(linked.join("res/xml/flui_locales.xml"), "proto locales").expect("locales");
        let pictures = linked.join("res/mipmap-mdpi-v4");
        std::fs::create_dir_all(&pictures).expect("resources");
        std::fs::write(pictures.join("flui_icon_picture.png"), "a picture").expect("picture");
        let bundle = dir.path().join("notes.aab");
        write_bundle(&linked, &parts.spec(), &bundle).expect("written");

        let mut archive = ZipArchive::new(File::open(&bundle).expect("open")).expect("zip");
        let mut held = Vec::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).expect("entry");
            assert_eq!(entry.compression(), CompressionMethod::Deflated);
            let name = entry.name().expect("a UTF-8 name").to_string();
            let mut contents = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut contents).expect("read");
            held.push((name, contents));
        }
        let text = |entry: &str, contents: &str| (entry.to_owned(), contents.as_bytes().to_vec());
        assert_eq!(
            held,
            [
                ("BundleConfig.pb".to_owned(), bundle_config().0),
                text("base/manifest/AndroidManifest.xml", "proto manifest"),
                text("base/resources.pb", "proto table"),
                text("base/res/mipmap-mdpi-v4/flui_icon_picture.png", "a picture"),
                text("base/res/xml/flui_locales.xml", "proto locales"),
                (
                    "base/native.pb".to_owned(),
                    native_libraries(["arm64-v8a", "x86_64"].into_iter())
                        .expect("known ABIs")
                        .0
                ),
                text("base/dex/classes.dex", "first"),
                text("base/dex/classes2.dex", "second"),
                text("base/lib/arm64-v8a/libnotes.so", &"arm64-v8a".repeat(200)),
                text("base/lib/x86_64/libnotes.so", &"x86_64".repeat(200)),
                text("base/assets/flui_assets/assets/data/hello.txt", "hello"),
            ]
        );
        assert!(!is_signed(&bundle).expect("read"), "nothing signed it yet");
    }

    /// The whole step against stand-ins for `aapt2` and `jarsigner`: the
    /// bundle appears only once it is signed, and a `jarsigner` that fails
    /// leaves the earlier one in place and says what the tool printed.
    #[cfg(unix)]
    #[tokio::test]
    async fn only_a_signed_bundle_reaches_the_output() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("temp");
        let tool = |path: &str, script: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("directory");
            std::fs::write(&path, format!("#!/bin/sh\nset -e\n{script}\n")).expect("tool");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("executable");
            path
        };
        let target = crate::build::platform_floor::ANDROID_TARGET_SDK;
        // `aapt2 compile <resource> -o <zip>`, then
        // `aapt2 link … -o <dir> --proto-format --output-to-dir <zip>`, in a
        // directory that is there and empty.
        tool(
            "sdk/build-tools/36.0.0/aapt2",
            "if [ \"$1\" = compile ]; then cp \"$2\" \"$4\"; exit; fi\n\
             case \"$*\" in *' --proto-format --output-to-dir '*/resources.zip) ;; *) exit 3 ;; esac\n\
             for compiled; do :; done\n\
             while [ \"$1\" != -o ]; do shift; done\n\
             rmdir \"$2\"\nmkdir -p \"$2/res/xml\"\n\
             cp \"$compiled\" \"$2/res/xml/flui_locales.xml\"\n\
             echo manifest > \"$2/AndroidManifest.xml\"; echo table > \"$2/resources.pb\"",
        );
        tool("sdk/build-tools/36.0.0/zipalign", "exit 1");
        tool("sdk/build-tools/36.0.0/apksigner", "exit 1");
        let platform = dir.path().join(format!("sdk/platforms/android-{target}"));
        std::fs::create_dir_all(&platform).expect("platform");
        std::fs::write(platform.join("android.jar"), "").expect("android.jar");
        let tools = BuildTools::locate(&dir.path().join("sdk"), None).expect("located");
        // `-signedjar <signed> <bundle> <alias>` ends the command line.
        let signs = Jarsigner(tool(
            "signs",
            "while [ \"$1\" != -signedjar ]; do shift; done\ncp \"$3\" \"$2\"",
        ));
        let fails = Jarsigner(tool(
            "fails",
            "echo 'keystore password was incorrect'; exit 1",
        ));

        let parts = Parts::in_dir(&dir.path().join("project"));
        let work = dir.path().join("out/aab-work");
        let output = dir.path().join("out/notes.aab");
        let spec = parts.spec();
        let refused = tools.bundle(&spec, &fails, &work, &output).await;
        assert!(!output.exists(), "an unsigned bundle was delivered");
        assert!(
            matches!(&refused, Err(BuildError::CommandFailed { stderr, .. })
                if stderr.contains("password was incorrect")),
            "{refused:?}"
        );

        // What the failed build left in the work directory does not stop the
        // next one.
        tools
            .bundle(&spec, &signs, &work, &output)
            .await
            .expect("signed");
        let first = std::fs::read(&output).expect("the bundle");
        assert!(!work.exists(), "the unsigned bundle was left behind");

        tools
            .bundle(&spec, &fails, &work, &output)
            .await
            .expect_err("jarsigner failed");
        assert_eq!(std::fs::read(&output).expect("the earlier bundle"), first);
    }
}
