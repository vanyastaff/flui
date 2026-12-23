//! The `.ipa` to upload: which application and build it holds, read from the
//! archive itself, and what App Store Connect refuses of it found before a
//! byte is sent.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use super::Error;

/// The most bytes the bundle's `Info.plist` may take.
const MAX_PLIST_BYTES: u64 = 1024 * 1024;

/// An archive App Store Connect may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Archive {
    pub(crate) path: PathBuf,
    /// The archive's size in bytes, the one App Store Connect is told.
    pub(crate) size: u64,
    /// `CFBundleIdentifier`.
    pub(crate) bundle_id: String,
    /// `CFBundleShortVersionString`.
    pub(crate) version: String,
    /// `CFBundleVersion`.
    pub(crate) build: String,
}

impl Archive {
    /// Read the archive at `path`.
    ///
    /// # Errors
    ///
    /// [`Error::Archive`] for a file that is not an `.ipa` of one application,
    /// and for what App Store Connect refuses of every archive: a Simulator
    /// build, no signature, no provisioning profile, no icon.
    pub(crate) fn read(path: &Path) -> Result<Self, Error> {
        let refuse = |reason: String| Error::Archive {
            path: path.to_path_buf(),
            reason,
        };
        let file = File::open(path).map_err(|error| refuse(error.to_string()))?;
        let size = file
            .metadata()
            .map_err(|error| refuse(error.to_string()))?
            .len();
        let mut zip =
            ZipArchive::new(file).map_err(|error| refuse(format!("not an .ipa: {error}")))?;
        let mut bundles = Vec::new();
        for name in zip.file_names() {
            let name = name.map_err(|error| refuse(format!("not an .ipa: {error}")))?;
            let bundle = name
                .strip_suffix("/Info.plist")
                .filter(|bundle| bundle.matches('/').count() == 1)
                .filter(|bundle| bundle.starts_with("Payload/"));
            bundles.extend(bundle.map(str::to_owned));
        }
        let [bundle] = bundles.as_slice() else {
            return Err(refuse(
                "not an .ipa: it holds no one application under Payload/".to_owned(),
            ));
        };
        let mut plist = Vec::new();
        zip.by_name(&format!("{bundle}/Info.plist"))
            .map_err(|error| refuse(error.to_string()))?
            .take(MAX_PLIST_BYTES + 1)
            .read_to_end(&mut plist)
            .map_err(|error| refuse(format!("its Info.plist cannot be read: {error}")))?;
        if plist.len() as u64 > MAX_PLIST_BYTES {
            return Err(refuse("its Info.plist is larger than any is".to_owned()));
        }
        let plist = plist::Value::from_reader(std::io::Cursor::new(plist))
            .map_err(|error| refuse(format!("its Info.plist cannot be read: {error}")))?;
        let keys = plist
            .as_dictionary()
            .ok_or_else(|| refuse("its Info.plist is not a dictionary".to_owned()))?;
        let text = |key: &str| {
            keys.get(key)
                .and_then(plist::Value::as_string)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| refuse(format!("its Info.plist states no {key}")))
        };
        let archive = Self {
            path: path.to_path_buf(),
            size,
            bundle_id: text("CFBundleIdentifier")?,
            version: text("CFBundleShortVersionString")?,
            build: text("CFBundleVersion")?,
        };

        let for_a_device = keys
            .get("CFBundleSupportedPlatforms")
            .and_then(plist::Value::as_array)
            .is_some_and(|platforms| {
                platforms
                    .iter()
                    .any(|platform| platform.as_string() == Some("iPhoneOS"))
            });
        if !for_a_device {
            return Err(refuse("it was not built for an iOS device".to_owned()));
        }
        for (entry, missing) in [
            (
                "_CodeSignature/CodeResources",
                "it is not signed: name a distribution certificate and an App Store profile in \
                 flui.toml's [signing.apple]",
            ),
            (
                "embedded.mobileprovision",
                "it carries no provisioning profile: name an App Store profile in flui.toml's \
                 [signing.apple]",
            ),
        ] {
            if zip.index_for_name(&format!("{bundle}/{entry}")).is_none() {
                return Err(refuse(missing.to_owned()));
            }
        }
        let icon = keys
            .get("CFBundleIcons")
            .and_then(plist::Value::as_dictionary)
            .and_then(|icons| icons.get("CFBundlePrimaryIcon"))
            .and_then(plist::Value::as_dictionary)
            .is_some_and(|icon| icon.contains_key("CFBundleIconName"));
        if !icon && !keys.contains_key("CFBundleIconName") {
            return Err(refuse(
                "it has no icon: name one in flui.toml's [app] icon".to_owned(),
            ));
        }
        Ok(archive)
    }
}

/// An archive at `path` with the entries `held` under `Payload/Notes.app/`.
#[cfg(test)]
pub(crate) fn sample(path: &Path, held: &[(&str, &[u8])]) {
    use std::io::Write as _;

    let mut zip = zip::ZipWriter::new(File::create(path).expect("the archive"));
    for (name, bytes) in held {
        zip.start_file(
            format!("Payload/Notes.app/{name}"),
            zip::write::SimpleFileOptions::default(),
        )
        .expect("an entry");
        zip.write_all(bytes).expect("written");
    }
    zip.finish().expect("the archive");
}

/// The entries of an archive App Store Connect may take.
#[cfg(test)]
pub(crate) const UPLOADABLE: [(&str, &[u8]); 3] = [
    (
        "Info.plist",
        br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.example.notes</string>
<key>CFBundleShortVersionString</key><string>1.2.0</string>
<key>CFBundleVersion</key><string>12</string>
<key>CFBundleSupportedPlatforms</key><array><string>iPhoneOS</string></array>
<key>CFBundleIcons</key><dict><key>CFBundlePrimaryIcon</key><dict>
<key>CFBundleIconName</key><string>AppIcon</string></dict></dict>
</dict></plist>"#,
    ),
    ("_CodeSignature/CodeResources", b"<plist/>"),
    ("embedded.mobileprovision", b"a profile"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The application and the build come from the archive, whatever
    /// `flui.toml` says by the time it is uploaded.
    #[test]
    fn an_archive_says_which_build_it_holds() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("Notes.ipa");
        // A nested application's Info.plist is not the archive's.
        let nested: [(&str, &[u8]); 1] = [("PlugIns/Share.appex/Info.plist", b"<plist/>")];
        sample(&path, &[&UPLOADABLE[..], &nested[..]].concat());
        assert_eq!(
            Archive::read(&path).expect("an archive"),
            Archive {
                size: std::fs::metadata(&path).expect("metadata").len(),
                path,
                bundle_id: "com.example.notes".to_owned(),
                version: "1.2.0".to_owned(),
                build: "12".to_owned(),
            }
        );
    }

    /// What App Store Connect refuses of an archive is said before the
    /// upload, each with what to change.
    #[test]
    fn an_archive_the_store_refuses_is_not_sent() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("Notes.ipa");
        let plist = std::str::from_utf8(UPLOADABLE[0].1).expect("XML");
        let edited = |from: &str, to: &str| {
            assert!(plist.contains(from), "{from}");
            plist.replace(from, to).into_bytes()
        };
        let simulator = edited("iPhoneOS", "iPhoneSimulator");
        let no_icon = edited("CFBundleIconName", "Other");
        let no_build = edited("CFBundleVersion", "Other");
        let huge = [plist.as_bytes(), &vec![b' '; 1024 * 1024]].concat();
        let [stated, signature, profile] = UPLOADABLE;
        type Held<'a> = Vec<(&'a str, &'a [u8])>;
        let cases: [(Held<'_>, &str); 7] = [
            (
                vec![("Info.plist", &simulator), signature, profile],
                "not built for an iOS device",
            ),
            (
                vec![("Info.plist", &no_icon), signature, profile],
                "[app] icon",
            ),
            (
                vec![("Info.plist", &no_build), signature, profile],
                "CFBundleVersion",
            ),
            (
                vec![("Info.plist", &huge), signature, profile],
                "larger than any",
            ),
            (vec![stated, profile], "not signed"),
            (vec![stated, signature], "no provisioning profile"),
            (vec![signature, profile], "no one application"),
        ];
        for (held, said) in cases {
            sample(&path, &held);
            let refused = Archive::read(&path).expect_err(said).to_string();
            assert!(refused.contains(said), "{refused}");
            assert!(refused.contains("Notes.ipa"), "{refused}");
        }
        std::fs::write(&path, b"no archive").expect("written");
        assert!(Archive::read(&path).is_err());
    }
}
