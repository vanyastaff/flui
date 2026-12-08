//! The command lines that sign a bundle and read a profile: `codesign` for
//! each code item, inside out and never signing with `--deep`, its
//! verification, and `security cms -D`. Pure argument lists, so the tests and
//! `--dry-run` read them on any host.
//!
//! Apple's rules ("Creating distribution-signed code for the Mac",
//! <https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac>,
//! and the `codesign(1)` page): sign a nested item before what contains it,
//! give entitlements only to a main executable, never to library code, and
//! do not sign with `--deep`, which applies one item's options and
//! entitlements to every nested one. The same article names `--deep` as
//! "helpful in some specific circumstances (for example, in verifying a code
//! signature)", so the verification takes it. Mac code signed with a
//! certificate takes a secure timestamp on every item and the hardened
//! runtime on each main executable alone: "If you're signing a main
//! executable for Developer ID distribution, add the `-o runtime` option to
//! enable the Hardened Runtime", and Apple's sequence there signs the
//! framework with `codesign -s "Developer ID Application" -f --timestamp`,
//! the app extension and the app with `-o runtime` as well. Notarisation
//! refuses a main executable without it ("The executable does not have the
//! hardened runtime enabled", "Resolving common notarization issues",
//! <https://developer.apple.com/documentation/security/resolving-common-notarization-issues>);
//! the flag "opts signed processes into a hardened runtime environment"
//! (codesign(1)), so it is the main executable's that counts.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::Identity;
use crate::build::apple_opening::ApplePlatform;

/// What one item `codesign` signs is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodeItem<'a> {
    /// The bundle itself, whose main executable claims `entitlements`.
    Bundle { entitlements: Option<&'a Path> },
    /// Library code nested in the bundle: a framework or a dynamic library,
    /// which takes no entitlements and no hardened runtime.
    Library,
    /// A bundle nested in the bundle with a main executable of its own: an
    /// app extension, an XPC service, a helper or a login item. It is
    /// signed with no entitlements: FLUI derives them for the application
    /// alone.
    NestedExecutable,
}

/// One item of nested code, signed before the bundle that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NestedCode {
    pub(crate) path: PathBuf,
    pub(crate) kind: CodeItem<'static>,
}

/// `codesign`'s arguments that sign the code item at `path`, of `kind`,
/// with `identity`. On a Mac a certificate adds a secure timestamp to every
/// item and the hardened runtime to every main executable; an ad hoc
/// signature takes neither, and no iOS item does.
#[must_use]
pub(crate) fn sign_args(
    identity: &Identity,
    platform: ApplePlatform,
    path: &Path,
    kind: CodeItem<'_>,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        OsString::from("--force"),
        OsString::from("--sign"),
        OsString::from(identity.as_str()),
    ];
    let certificate = matches!(identity, Identity::Certificate(_));
    if platform == ApplePlatform::Macos && certificate {
        if kind != CodeItem::Library {
            args.extend([OsString::from("--options"), OsString::from("runtime")]);
        }
        args.push(OsString::from("--timestamp"));
    }
    if let CodeItem::Bundle {
        entitlements: Some(entitlements),
    } = kind
    {
        args.push(OsString::from("--entitlements"));
        args.push(entitlements.as_os_str().to_owned());
    }
    args.push(path.as_os_str().to_owned());
    args
}

/// `codesign`'s arguments that verify the signed `bundle` and, with
/// `--deep`, every item it nests.
#[must_use]
pub(crate) fn verify_args(bundle: &Path) -> Vec<OsString> {
    vec![
        OsString::from("--verify"),
        OsString::from("--deep"),
        OsString::from("--strict"),
        OsString::from("--verbose=2"),
        bundle.as_os_str().to_owned(),
    ]
}

/// `security`'s arguments that print the property list the provisioning
/// profile at `profile` wraps in its signature (TN3125).
#[must_use]
pub(crate) fn decode_profile_args(profile: &Path) -> Vec<OsString> {
    vec![
        OsString::from("cms"),
        OsString::from("-D"),
        OsString::from("-i"),
        profile.as_os_str().to_owned(),
    ]
}

/// Where a bundle of `platform` carries its provisioning profile (TN3125).
#[must_use]
pub(crate) fn embedded_profile(bundle: &Path, platform: ApplePlatform) -> PathBuf {
    match platform {
        ApplePlatform::Ios => bundle.join("embedded.mobileprovision"),
        ApplePlatform::Macos => bundle.join("Contents").join("embedded.provisionprofile"),
    }
}

/// A directory, relative to the bundle or framework version that holds
/// it, the extensions of the code it holds, and what that code is.
type Place = (&'static str, &'static [&'static str], CodeItem<'static>);

/// The extensions of a bundle with a main executable of its own that a Mac
/// bundle nests.
const NESTED_BUNDLES: &[&str] = &["app", "appex", "xpc"];

/// How many levels of nested code are searched: the bundle's own code is
/// the first, the code inside one of those items the second. Code deeper
/// than this is refused, not left unsigned.
pub(super) const MAX_NESTING: usize = 4;

/// The code places of a macOS framework version (`Versions/A`), from the
/// same article's "macOS framework" rows.
const FRAMEWORK_PLACES: &[Place] = &[
    ("Frameworks", &["framework", "dylib"], CodeItem::Library),
    ("PlugIns", NESTED_BUNDLES, CodeItem::NestedExecutable),
    ("Helpers", NESTED_BUNDLES, CodeItem::NestedExecutable),
];

/// The places a bundle of `platform` holds nested code, from Apple's
/// "Placing content in a bundle"
/// (<https://developer.apple.com/documentation/bundleresources/placing-content-in-a-bundle>):
/// each directory relative to the bundle, the extensions of the code it
/// holds, and what that code is. Library code comes first, since what a
/// nested executable links is signed before it.
#[must_use]
pub(crate) fn nested_code_places(platform: ApplePlatform) -> &'static [Place] {
    match platform {
        ApplePlatform::Ios => &[
            ("Frameworks", &["framework", "dylib"], CodeItem::Library),
            ("PlugIns", &["appex"], CodeItem::NestedExecutable),
        ],
        ApplePlatform::Macos => &[
            (
                "Contents/Frameworks",
                &["framework", "dylib"],
                CodeItem::Library,
            ),
            (
                "Contents/PlugIns",
                NESTED_BUNDLES,
                CodeItem::NestedExecutable,
            ),
            (
                "Contents/XPCServices",
                NESTED_BUNDLES,
                CodeItem::NestedExecutable,
            ),
            (
                "Contents/Helpers",
                NESTED_BUNDLES,
                CodeItem::NestedExecutable,
            ),
            (
                "Contents/Library/LoginItems",
                NESTED_BUNDLES,
                CodeItem::NestedExecutable,
            ),
        ],
    }
}

/// The code `bundle` of `platform` nests, each item signed before what
/// holds it: place by place, in name order within a place, and on a Mac the
/// code inside each item before the item, deepest first. A Mac framework's
/// code is in its versions' `Frameworks`, `PlugIns` and `Helpers`, a nested
/// Mac bundle's in the places of [`nested_code_places`]; an iOS item nests
/// none, since "a nested bundle, like an app extension, can't include a
/// framework" (the same article). No symbolic link is followed, so a
/// framework's `Versions/Current` is not searched twice and a link out of
/// the bundle is never signed; the bundle's resources, `flui_assets/`
/// among them, are no code place. A place the bundle lacks holds none.
///
/// # Errors
///
/// A place exists and cannot be read, or code is nested deeper than
/// [`MAX_NESTING`] levels.
pub(crate) fn nested_code(
    bundle: &Path,
    platform: ApplePlatform,
) -> std::io::Result<Vec<NestedCode>> {
    let mut nested = Vec::new();
    collect_code(
        bundle,
        nested_code_places(platform),
        platform,
        1,
        &mut nested,
    )?;
    Ok(nested)
}

/// Push the code at `places` under `container`, at nesting `depth`, onto
/// `nested`, each item after the code inside it.
fn collect_code(
    container: &Path,
    places: &[Place],
    platform: ApplePlatform,
    depth: usize,
    nested: &mut Vec<NestedCode>,
) -> std::io::Result<()> {
    for (place, extensions, kind) in places {
        let dir = container.join(place);
        let mut found = Vec::new();
        for entry in real_entries(&dir)? {
            let code = entry.extension().is_some_and(|extension| {
                extensions
                    .iter()
                    .any(|wanted| extension == std::ffi::OsStr::new(wanted))
            });
            if code {
                found.push(entry);
            }
        }
        if depth > MAX_NESTING
            && let Some(deepest) = found.first()
        {
            return Err(std::io::Error::other(format!(
                "{} is nested code more than {MAX_NESTING} levels deep, which the build does not \
                 search",
                deepest.display()
            )));
        }
        found.sort();
        for path in found {
            if platform == ApplePlatform::Macos {
                collect_inside(&path, platform, depth + 1, nested)?;
            }
            nested.push(NestedCode { path, kind: *kind });
        }
    }
    Ok(())
}

/// Push the code inside the Mac code item at `item` onto `nested`: a
/// framework's in each of its versions, a bundle's in its own places; a
/// dynamic library holds none.
fn collect_inside(
    item: &Path,
    platform: ApplePlatform,
    depth: usize,
    nested: &mut Vec<NestedCode>,
) -> std::io::Result<()> {
    match item.extension().and_then(std::ffi::OsStr::to_str) {
        Some("dylib") => Ok(()),
        Some("framework") => {
            let mut versions = real_entries(&item.join("Versions"))?;
            versions.sort();
            for version in versions {
                if std::fs::symlink_metadata(&version)?.is_dir() {
                    collect_code(&version, FRAMEWORK_PLACES, platform, depth, nested)?;
                }
            }
            Ok(())
        }
        _ => collect_code(item, nested_code_places(platform), platform, depth, nested),
    }
}

/// The entries of the directory `dir` that are not symbolic links; none
/// when nothing is there, or what is there is a link or a file.
fn real_entries(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(Vec::new()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_symlink() {
            entries.push(entry.path());
        }
    }
    Ok(entries)
}

/// `program` and `args` as one line a shell reads back the same: each
/// argument holding anything but letters, digits and `-_./:=@%+,` is put in
/// single quotes.
#[must_use]
pub(crate) fn shell_line(program: &str, args: &[OsString]) -> String {
    let mut line = program.to_owned();
    for arg in args {
        let arg = arg.to_string_lossy();
        line.push(' ');
        let plain = !arg.is_empty()
            && arg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
        if plain {
            line.push_str(&arg);
        } else {
            line.push('\'');
            line.push_str(&arg.replace('\'', "'\\''"));
            line.push('\'');
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{CodeItem, NestedCode, nested_code, shell_line, sign_args, verify_args};
    use crate::build::apple_opening::ApplePlatform;
    use crate::build::apple_signing::Identity;

    fn line(args: &[std::ffi::OsString]) -> String {
        shell_line("codesign", args)
    }

    fn developer() -> Identity {
        Identity::try_new("Apple Development: Jane Doe (ABCDE12345)").expect("a name")
    }

    /// A device bundle is signed with the certificate and its entitlements,
    /// without the Mac's runtime and timestamp, and without `--deep`; a
    /// nested iOS item takes neither entitlements nor runtime.
    #[test]
    fn a_device_bundle_is_signed_with_its_entitlements() {
        let args = sign_args(
            &developer(),
            ApplePlatform::Ios,
            Path::new("/out/Notes.app"),
            CodeItem::Bundle {
                entitlements: Some(Path::new("/scratch/Notes.entitlements")),
            },
        );
        assert_eq!(
            line(&args),
            "codesign --force --sign 'Apple Development: Jane Doe (ABCDE12345)' --entitlements \
             /scratch/Notes.entitlements /out/Notes.app"
        );
        for kind in [CodeItem::Library, CodeItem::NestedExecutable] {
            assert_eq!(
                line(&sign_args(
                    &developer(),
                    ApplePlatform::Ios,
                    Path::new("/out/Notes.app/PlugIns/Share.appex"),
                    kind,
                )),
                "codesign --force --sign 'Apple Development: Jane Doe (ABCDE12345)' \
                 /out/Notes.app/PlugIns/Share.appex",
                "{kind:?}"
            );
        }
    }

    /// A Simulator bundle is signed ad hoc, with no device entitlements, and
    /// so is an ad hoc Mac bundle and anything it nests: no runtime and no
    /// timestamp, which an ad hoc signature cannot take.
    #[test]
    fn a_simulator_bundle_is_signed_ad_hoc() {
        for platform in [ApplePlatform::Ios, ApplePlatform::Macos] {
            for kind in [
                CodeItem::Bundle { entitlements: None },
                CodeItem::Library,
                CodeItem::NestedExecutable,
            ] {
                let args = sign_args(
                    &Identity::AdHoc,
                    platform,
                    Path::new("/out/Notes.app"),
                    kind,
                );
                assert_eq!(line(&args), "codesign --force --sign - /out/Notes.app");
            }
        }
    }

    /// Mac code signed with a certificate takes a secure timestamp, and
    /// each main executable, the bundle's and a nested one's, the hardened
    /// runtime; library code takes the timestamp alone, as in Apple's
    /// sequence, and only the bundle takes entitlements.
    #[test]
    fn a_mac_bundle_takes_the_runtime_and_a_timestamp() {
        let identity =
            Identity::try_new("0123456789ABCDEF0123456789ABCDEF01234567").expect("a hash");
        let signed = |path: &str, kind| {
            line(&sign_args(
                &identity,
                ApplePlatform::Macos,
                Path::new(path),
                kind,
            ))
        };
        assert_eq!(
            signed(
                "/out/Notes.app",
                CodeItem::Bundle {
                    entitlements: Some(Path::new("/scratch/Notes.entitlements"))
                }
            ),
            "codesign --force --sign 0123456789ABCDEF0123456789ABCDEF01234567 --options runtime \
             --timestamp --entitlements /scratch/Notes.entitlements /out/Notes.app"
        );
        assert_eq!(
            signed(
                "/out/Notes.app/Contents/PlugIns/Share.appex",
                CodeItem::NestedExecutable
            ),
            "codesign --force --sign 0123456789ABCDEF0123456789ABCDEF01234567 --options runtime \
             --timestamp /out/Notes.app/Contents/PlugIns/Share.appex"
        );
        assert_eq!(
            signed(
                "/out/Notes.app/Contents/Frameworks/Core.framework",
                CodeItem::Library
            ),
            "codesign --force --sign 0123456789ABCDEF0123456789ABCDEF01234567 --timestamp \
             /out/Notes.app/Contents/Frameworks/Core.framework"
        );
    }

    /// The signed bundle is verified strictly, its nested code included.
    #[test]
    fn the_signature_is_verified_strictly() {
        assert_eq!(
            line(&verify_args(Path::new("/out/My Notes.app"))),
            "codesign --verify --deep --strict --verbose=2 '/out/My Notes.app'"
        );
    }

    /// The nested code is what Apple's bundle layout places in each code
    /// directory, library code first and in name order within a place; a
    /// file of another kind there and a bundle without the places nest
    /// none.
    #[test]
    fn the_nested_code_is_found_where_a_bundle_places_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let make = |bundle: &Path, entries: &[&str]| {
            for entry in entries {
                let path = bundle.join(entry);
                std::fs::create_dir_all(path.parent().expect("a parent")).expect("a place");
                if path
                    .extension()
                    .is_some_and(|extension| extension == "dylib")
                {
                    std::fs::write(&path, b"").expect("a library");
                } else {
                    std::fs::create_dir_all(&path).expect("a bundle");
                }
            }
        };
        let found = |bundle: &Path, platform| -> Vec<(PathBuf, CodeItem<'static>)> {
            nested_code(bundle, platform)
                .expect("readable")
                .into_iter()
                .map(|NestedCode { path, kind }| (path, kind))
                .collect()
        };

        let ios = dir.path().join("Notes.app");
        assert_eq!(found(&ios, ApplePlatform::Ios), Vec::new());
        make(
            &ios,
            &[
                "PlugIns/Share.appex",
                "Frameworks/libz.dylib",
                "Frameworks/Core.framework",
                "Frameworks/README",
                "PlugIns/notes.txt",
            ],
        );
        assert_eq!(
            found(&ios, ApplePlatform::Ios),
            vec![
                (ios.join("Frameworks/Core.framework"), CodeItem::Library),
                (ios.join("Frameworks/libz.dylib"), CodeItem::Library),
                (ios.join("PlugIns/Share.appex"), CodeItem::NestedExecutable),
            ]
        );

        let mac = dir.path().join("Mac.app");
        make(
            &mac,
            &[
                "Contents/Library/LoginItems/Launcher.app",
                "Contents/Helpers/Helper.app",
                "Contents/XPCServices/Fetch.xpc",
                "Contents/PlugIns/Share.appex",
                "Contents/Frameworks/libz.dylib",
                "Contents/Frameworks/Core.framework",
                "Contents/Resources/Other.framework",
            ],
        );
        let contents = mac.join("Contents");
        assert_eq!(
            found(&mac, ApplePlatform::Macos),
            vec![
                (
                    contents.join("Frameworks/Core.framework"),
                    CodeItem::Library
                ),
                (contents.join("Frameworks/libz.dylib"), CodeItem::Library),
                (
                    contents.join("PlugIns/Share.appex"),
                    CodeItem::NestedExecutable
                ),
                (
                    contents.join("XPCServices/Fetch.xpc"),
                    CodeItem::NestedExecutable
                ),
                (
                    contents.join("Helpers/Helper.app"),
                    CodeItem::NestedExecutable
                ),
                (
                    contents.join("Library/LoginItems/Launcher.app"),
                    CodeItem::NestedExecutable
                ),
            ]
        );
    }

    /// On a Mac the code inside each nested item is found before the item,
    /// deepest first: a framework's in its version's `Frameworks`,
    /// `PlugIns` and `Helpers`, a nested bundle's in its own `Contents`
    /// places. A link is never followed, so `Versions/Current` is not
    /// searched twice and a framework linked from outside is not signed;
    /// code past the nesting bound is refused. An iOS item nests none, and
    /// the assets an iOS bundle carries at its root are never code.
    #[cfg(unix)]
    #[test]
    fn nested_code_is_found_inside_out_without_following_links() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().expect("temp dir");
        let mac = dir.path().join("Mac.app");
        let contents = mac.join("Contents");
        let core = contents.join("Frameworks/Core.framework");
        let inner = core.join("Versions/A/Frameworks/Inner.framework");
        for path in [
            inner.join("Versions/A/Frameworks"),
            core.join("Versions/A/Helpers/Tool.app/Contents/MacOS"),
            contents.join("PlugIns/Share.appex/Contents/Frameworks"),
            dir.path().join("Outside.framework/Versions/A/Frameworks"),
        ] {
            std::fs::create_dir_all(path).expect("a place");
        }
        std::fs::write(inner.join("Versions/A/Frameworks/libdeep.dylib"), b"").expect("a dylib");
        std::fs::write(
            contents.join("PlugIns/Share.appex/Contents/Frameworks/libshare.dylib"),
            b"",
        )
        .expect("a dylib");
        std::fs::write(
            dir.path()
                .join("Outside.framework/Versions/A/Frameworks/libout.dylib"),
            b"",
        )
        .expect("a dylib");
        symlink("A", core.join("Versions/Current")).expect("Current");
        symlink("A", inner.join("Versions/Current")).expect("Current");
        symlink("Versions/Current/Frameworks", core.join("Frameworks")).expect("a root link");
        symlink(
            dir.path().join("Outside.framework"),
            contents.join("Frameworks/Outside.framework"),
        )
        .expect("a link out");
        let found: Vec<(PathBuf, CodeItem<'static>)> = nested_code(&mac, ApplePlatform::Macos)
            .expect("readable")
            .into_iter()
            .map(|NestedCode { path, kind }| (path, kind))
            .collect();
        assert_eq!(
            found,
            vec![
                (
                    inner.join("Versions/A/Frameworks/libdeep.dylib"),
                    CodeItem::Library
                ),
                (inner.clone(), CodeItem::Library),
                (
                    core.join("Versions/A/Helpers/Tool.app"),
                    CodeItem::NestedExecutable
                ),
                (core.clone(), CodeItem::Library),
                (
                    contents.join("PlugIns/Share.appex/Contents/Frameworks/libshare.dylib"),
                    CodeItem::Library
                ),
                (
                    contents.join("PlugIns/Share.appex"),
                    CodeItem::NestedExecutable
                ),
            ]
        );

        // Five frameworks, each in the one before: the fifth is refused.
        let deep = dir.path().join("Deep.app");
        let mut path = deep.join("Contents/Frameworks/F1.framework");
        for level in 2..=5 {
            path = path.join(format!("Versions/A/Frameworks/F{level}.framework"));
        }
        std::fs::create_dir_all(&path).expect("a deep chain");
        let refused = nested_code(&deep, ApplePlatform::Macos).expect_err("too deep");
        assert!(
            refused
                .to_string()
                .contains("F5.framework is nested code more than 4 levels deep"),
            "{refused}"
        );
        std::fs::remove_dir_all(&path).expect("the fifth level removed");
        assert_eq!(
            nested_code(&deep, ApplePlatform::Macos)
                .expect("four levels")
                .len(),
            4
        );

        let ios = dir.path().join("Notes.app");
        let assets = ios.join(crate::build::assets::PACKAGE_DIR);
        for path in [
            ios.join("PlugIns/Share.appex/Frameworks/Inside.framework"),
            assets.join("Frameworks/Asset.framework"),
            assets.join("PlugIns/Asset.appex"),
        ] {
            std::fs::create_dir_all(path).expect("a directory");
        }
        assert_eq!(
            nested_code(&ios, ApplePlatform::Ios)
                .expect("readable")
                .into_iter()
                .map(|NestedCode { path, .. }| path)
                .collect::<Vec<_>>(),
            vec![ios.join("PlugIns/Share.appex")]
        );
    }
}
