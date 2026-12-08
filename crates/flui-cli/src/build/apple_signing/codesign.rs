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
//! certificate takes a secure timestamp, and each main executable the
//! hardened runtime (`--options runtime`), which notarisation requires;
//! Apple's own sequence there signs a framework without it.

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

/// The places a bundle of `platform` holds nested code, from Apple's
/// "Placing content in a bundle"
/// (<https://developer.apple.com/documentation/bundleresources/placing-content-in-a-bundle>):
/// each directory relative to the bundle, the extensions of the code it
/// holds, and what that code is. Library code comes first, since what a
/// nested executable links is signed before it.
#[must_use]
pub(crate) fn nested_code_places(
    platform: ApplePlatform,
) -> &'static [(&'static str, &'static [&'static str], CodeItem<'static>)] {
    const NESTED_BUNDLES: &[&str] = &["app", "appex", "xpc"];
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

/// The code `bundle` of `platform` nests directly in the places of
/// [`nested_code_places`], each signed before the bundle: place by place,
/// in name order within a place. A place the bundle lacks holds none. Code
/// nested inside a nested item is not searched.
///
/// # Errors
///
/// When a place exists and cannot be read.
pub(crate) fn nested_code(
    bundle: &Path,
    platform: ApplePlatform,
) -> std::io::Result<Vec<NestedCode>> {
    let mut nested = Vec::new();
    for (place, extensions, kind) in nested_code_places(platform) {
        let entries = match std::fs::read_dir(bundle.join(place)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let mut found = Vec::new();
        for entry in entries {
            let path = entry?.path();
            let code = path.extension().is_some_and(|extension| {
                extensions
                    .iter()
                    .any(|wanted| extension == std::ffi::OsStr::new(wanted))
            });
            if code {
                found.push(path);
            }
        }
        found.sort();
        nested.extend(
            found
                .into_iter()
                .map(|path| NestedCode { path, kind: *kind }),
        );
    }
    Ok(nested)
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
}
