//! The iOS SDK a bundle is made with, and the `Info.plist` keys that state it.
//!
//! App Store Connect reads which Xcode and SDK made a bundle from its
//! `Info.plist` and refuses one that names none or one older than it takes
//! ([minimum SDK](https://developer.apple.com/app-store/submissions/)). Xcode
//! writes the keys into every product it builds; this build has no Xcode
//! project, so it asks the same tools and writes them itself.

use std::ffi::OsString;

use serde_json::{Map, Value};

use crate::build::error::{BuildError, BuildResult};
use crate::build::staging::RunTool;

/// The SDK an iOS bundle is made for, as Xcode's tools name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IosSdk {
    Device,
    Simulator,
}

impl IosSdk {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Device => "iphoneos",
            Self::Simulator => "iphonesimulator",
        }
    }

    /// The `Info.plist` keys Xcode states the SDK, itself and the Mac by.
    ///
    /// # Errors
    ///
    /// One of Xcode's tools fails, or says something other than a version.
    pub(crate) fn info_plist_keys(self, run: &mut RunTool<'_>) -> BuildResult<Map<String, Value>> {
        let mut line = |program: &str, args: &[&str]| -> BuildResult<String> {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            let said = run(program, &args)?;
            Ok(String::from_utf8_lossy(&said).trim().to_owned())
        };
        let mut shown = |what: &str| line("xcrun", &["--sdk", self.name(), what]);
        let version = shown("--show-sdk-version")?;
        let build = shown("--show-sdk-build-version")?;
        let mac_build = line("sw_vers", &["-buildVersion"])?;
        let said = line("xcodebuild", &["-version"])?;
        let xcode = Xcode::of(&said).ok_or_else(|| {
            BuildError::Other(format!(
                "xcodebuild -version names no Xcode version: {said}"
            ))
        })?;
        Ok([
            ("BuildMachineOSBuild", mac_build),
            (
                "DTCompiler",
                "com.apple.compilers.llvm.clang.1_0".to_owned(),
            ),
            ("DTPlatformBuild", build.clone()),
            ("DTPlatformName", self.name().to_owned()),
            ("DTPlatformVersion", version.clone()),
            ("DTSDKBuild", build),
            ("DTSDKName", format!("{}{version}", self.name())),
            ("DTXcode", xcode.version),
            ("DTXcodeBuild", xcode.build),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), Value::from(value)))
        .collect())
    }
}

/// What `xcodebuild -version` says, as `DTXcode` and `DTXcodeBuild` state it.
#[derive(Debug, PartialEq, Eq)]
struct Xcode {
    /// The major version, then one digit each of the minor and the patch,
    /// four digits at least: `0941` for 9.4.1, `2620` for 26.2.
    version: String,
    build: String,
}

impl Xcode {
    /// `Xcode 26.2` and `Build version 17C52`, each on a line of its own.
    fn of(said: &str) -> Option<Self> {
        let mut lines = said.lines();
        let mut numbers = lines.next()?.strip_prefix("Xcode ")?.trim().split('.');
        let mut number = || match numbers.next() {
            None => Some(0),
            Some(number) => number.parse::<u32>().ok(),
        };
        let (major, minor, patch) = (number()?, number()?, number()?);
        Some(Self {
            version: format!("{major:02}{minor}{patch}"),
            build: lines
                .find_map(|line| line.strip_prefix("Build version "))?
                .trim()
                .to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xcode_states_its_version_in_four_digits() {
        for (said, version, build) in [
            ("Xcode 9.4.1\nBuild version 9F2000", "0941", "9F2000"),
            ("Xcode 26.2\nBuild version 17C52\n", "2620", "17C52"),
            ("Xcode 27.0.1\nBuild version 18A5\n", "2701", "18A5"),
            ("Xcode 27\nBuild version 18A1", "2700", "18A1"),
        ] {
            let xcode = Xcode::of(said).expect(said);
            assert_eq!(
                (xcode.version.as_str(), xcode.build.as_str()),
                (version, build)
            );
        }
        for said in ["", "Xcode", "Xcode beta\nBuild version 1", "Xcode 26.2"] {
            assert_eq!(Xcode::of(said), None, "{said:?}");
        }
    }

    /// The keys are the ones Xcode writes, each from the tool that knows it.
    #[test]
    fn the_keys_name_the_sdk_the_xcode_and_the_mac() {
        let keys = IosSdk::Device
            .info_plist_keys(&mut |program, args| {
                let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
                Ok(match (program, args.join(" ").as_str()) {
                    ("xcrun", "--sdk iphoneos --show-sdk-version") => "26.2\n",
                    ("xcrun", "--sdk iphoneos --show-sdk-build-version") => "23C57\n",
                    ("sw_vers", "-buildVersion") => "25C56\n",
                    ("xcodebuild", "-version") => "Xcode 26.2\nBuild version 17C52\n",
                    other => panic!("no such tool: {other:?}"),
                }
                .as_bytes()
                .to_vec())
            })
            .expect("the keys");
        assert_eq!(
            Value::Object(keys),
            serde_json::json!({
                "BuildMachineOSBuild": "25C56",
                "DTCompiler": "com.apple.compilers.llvm.clang.1_0",
                "DTPlatformBuild": "23C57",
                "DTPlatformName": "iphoneos",
                "DTPlatformVersion": "26.2",
                "DTSDKBuild": "23C57",
                "DTSDKName": "iphoneos26.2",
                "DTXcode": "2620",
                "DTXcodeBuild": "17C52",
            })
        );
    }
}
