//! The command lines that sign a bundle and read a profile: `codesign` for
//! each code item, inside out and never with `--deep`, its verification, and
//! `security cms -D`. Pure argument lists, so the tests and `--dry-run` read
//! them on any host.
//!
//! Apple's rules ("Creating distribution-signed code for the Mac", the
//! `codesign(1)` page): sign a nested item before what contains it, give
//! entitlements only to the main executable, never library code, and do not
//! pass `--deep`, which applies one item's options and entitlements to every
//! nested one. A Mac bundle signed with a certificate takes the hardened
//! runtime (`--options runtime`) and a secure timestamp, which notarisation
//! requires.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::SigningIdentity;
use crate::build::apple_opening::ApplePlatform;

/// `codesign` and its arguments that sign one code item.
///
/// `entitlements` is given only for the bundle itself; `macos` with a
/// certificate adds the hardened runtime to the bundle and a secure
/// timestamp to every item.
#[must_use]
pub(crate) fn sign_args(
    identity: &SigningIdentity,
    platform: ApplePlatform,
    item: &Path,
    entitlements: Option<&Path>,
    main_bundle: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["--force".into(), "--sign".into(), identity.as_str().into()];
    let certificate = matches!(identity, SigningIdentity::Certificate(_));
    if platform == ApplePlatform::Macos && certificate {
        if main_bundle {
            args.extend(["--options".into(), "runtime".into()]);
        }
        args.push("--timestamp".into());
    }
    if let Some(entitlements) = entitlements.filter(|_| main_bundle) {
        args.push("--entitlements".into());
        args.push(entitlements.as_os_str().to_owned());
    }
    args.push(item.as_os_str().to_owned());
    args
}

/// `codesign`'s arguments that verify the signed `bundle` and what it
/// contains.
#[must_use]
pub(crate) fn verify_args(bundle: &Path) -> Vec<OsString> {
    vec![
        "--verify".into(),
        "--strict".into(),
        "--verbose=2".into(),
        bundle.as_os_str().to_owned(),
    ]
}

/// `security`'s arguments that print the property list a provisioning
/// profile's signature wraps (TN3125).
#[must_use]
pub(crate) fn decode_profile_args(profile: &Path) -> Vec<OsString> {
    vec![
        "cms".into(),
        "-D".into(),
        "-i".into(),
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

/// The code a bundle of `platform` nests, each signed before the bundle:
/// the frameworks and dynamic libraries in its `Frameworks` directory, in
/// name order. None when it has no such directory.
///
/// # Errors
///
/// When the directory exists and cannot be read.
pub(crate) fn nested_code(bundle: &Path, platform: ApplePlatform) -> std::io::Result<Vec<PathBuf>> {
    let frameworks = match platform {
        ApplePlatform::Ios => bundle.join("Frameworks"),
        ApplePlatform::Macos => bundle.join("Contents").join("Frameworks"),
    };
    let entries = match std::fs::read_dir(&frameworks) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut nested = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let code = path
            .extension()
            .is_some_and(|extension| extension == "framework" || extension == "dylib");
        if code {
            nested.push(path);
        }
    }
    nested.sort();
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
    use std::path::Path;

    use super::{nested_code, shell_line, sign_args, verify_args};
    use crate::build::apple_opening::ApplePlatform;
    use crate::build::apple_signing::SigningIdentity;

    fn line(args: &[std::ffi::OsString]) -> String {
        shell_line("codesign", args)
    }

    fn developer() -> SigningIdentity {
        SigningIdentity::try_new("Apple Development: Jane Doe (ABCDE12345)").expect("a name")
    }

    /// A device bundle is signed with the certificate and its entitlements,
    /// without the Mac's runtime and timestamp, and without `--deep`.
    #[test]
    fn a_device_bundle_is_signed_with_its_entitlements() {
        let args = sign_args(
            &developer(),
            ApplePlatform::Ios,
            Path::new("out/Notes.app"),
            Some(Path::new("Notes.entitlements")),
            true,
        );
        assert_eq!(
            line(&args),
            "codesign --force --sign 'Apple Development: Jane Doe (ABCDE12345)' --entitlements \
             Notes.entitlements out/Notes.app"
        );
    }

    /// A Simulator bundle is signed ad hoc, with no device entitlements, and
    /// so is an ad hoc Mac bundle: no runtime and no timestamp, which an
    /// ad hoc signature cannot take.
    #[test]
    fn a_simulator_bundle_is_signed_ad_hoc() {
        for platform in [ApplePlatform::Ios, ApplePlatform::Macos] {
            let args = sign_args(
                &SigningIdentity::AdHoc,
                platform,
                Path::new("out/Notes.app"),
                None,
                true,
            );
            assert_eq!(line(&args), "codesign --force --sign - out/Notes.app");
        }
    }

    /// A Mac bundle signed with a certificate takes the hardened runtime and
    /// a secure timestamp; a nested framework takes the timestamp and no
    /// entitlements, and is signed before the bundle.
    #[test]
    fn a_mac_bundle_takes_the_runtime_and_a_timestamp() {
        let identity =
            SigningIdentity::try_new("0123456789ABCDEF0123456789ABCDEF01234567").expect("a hash");
        let bundle = sign_args(
            &identity,
            ApplePlatform::Macos,
            Path::new("Notes.app"),
            Some(Path::new("Notes.entitlements")),
            true,
        );
        assert_eq!(
            line(&bundle),
            "codesign --force --sign 0123456789ABCDEF0123456789ABCDEF01234567 --options runtime \
             --timestamp --entitlements Notes.entitlements Notes.app"
        );
        let framework = sign_args(
            &identity,
            ApplePlatform::Macos,
            Path::new("Notes.app/Contents/Frameworks/Core.framework"),
            Some(Path::new("Notes.entitlements")),
            false,
        );
        assert_eq!(
            line(&framework),
            "codesign --force --sign 0123456789ABCDEF0123456789ABCDEF01234567 --timestamp \
             Notes.app/Contents/Frameworks/Core.framework"
        );
    }

    /// The signed bundle is verified strictly, its nested code included.
    #[test]
    fn the_signature_is_verified_strictly() {
        assert_eq!(
            line(&verify_args(Path::new("out/My Notes.app"))),
            "codesign --verify --strict --verbose=2 'out/My Notes.app'"
        );
    }

    /// The nested code is the frameworks and dynamic libraries in the
    /// bundle's `Frameworks`, in name order; a bundle without one nests
    /// none.
    #[test]
    fn the_nested_code_is_found_in_frameworks() {
        let dir = tempfile::tempdir().expect("temp dir");
        let bundle = dir.path().join("Notes.app");
        assert_eq!(
            nested_code(&bundle, ApplePlatform::Ios).expect("no Frameworks"),
            Vec::<std::path::PathBuf>::new()
        );
        let frameworks = bundle.join("Frameworks");
        std::fs::create_dir_all(frameworks.join("Core.framework")).expect("a framework");
        std::fs::write(frameworks.join("libz.dylib"), b"").expect("a library");
        std::fs::write(frameworks.join("README"), b"").expect("not code");
        assert_eq!(
            nested_code(&bundle, ApplePlatform::Ios).expect("Frameworks"),
            vec![
                frameworks.join("Core.framework"),
                frameworks.join("libz.dylib")
            ]
        );
    }
}
