//! `AppxManifest.xml`: what Windows reads of a package.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::MsixError;
use super::identity::{Identity, PackagePublisher};
use super::logo::Logo;
use crate::build::util::xml::xml_escape;
use crate::declarations::Declarations;

/// The oldest Windows the package installs on: Windows 10 1809, the first
/// release that installs an MSIX package natively. FLUI's own floor
/// (`platform-support.toml`) stays lower, since an unpackaged application
/// runs there and registers its schemes and file types itself.
const MIN_WINDOWS_VERSION: &str = "10.0.17763.0";
/// The newest Windows the manifest states it was tested on: Windows 11 24H2.
const MAX_WINDOWS_VERSION_TESTED: &str = "10.0.26100.0";

/// The most characters a protocol's name holds; the fewest is 2, which
/// [`UrlScheme`](crate::declarations::opening::UrlScheme) guarantees.
const MAX_PROTOCOL_CHARS: usize = 2048;
/// The most characters a `FileTypeAssociation` name holds.
const MAX_FILE_TYPE_ASSOCIATION_CHARS: usize = 64;

/// The `uap:Extension` elements of an application, one per URL scheme and
/// per file type it opens, each name checked against what the manifest
/// schema takes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Extensions(String);

impl Extensions {
    /// The extensions of what `declarations` say the application opens.
    ///
    /// # Errors
    ///
    /// [`MsixError::ProtocolName`] for a URL scheme longer than a protocol's
    /// name holds, [`MsixError::FileTypeName`] for an extension that is not
    /// a `FileTypeAssociation` name or that two file types share.
    pub(crate) fn try_new(declarations: &Declarations) -> Result<Self, MsixError> {
        let mut extensions = String::new();
        for (scheme, _) in declarations.url_schemes() {
            let scheme = scheme.as_str();
            if scheme.chars().count() > MAX_PROTOCOL_CHARS {
                return Err(MsixError::ProtocolName {
                    scheme: scheme.to_owned(),
                });
            }
            write!(
                extensions,
                "        <uap:Extension Category=\"windows.protocol\">\n          \
                 <uap:Protocol Name=\"{}\"/>\n        \
                 </uap:Extension>\n",
                xml_escape(scheme)
            )
            .expect("BUG: writing to a String does not fail");
        }
        let mut names = BTreeSet::new();
        for (file_type, _) in declarations.file_types() {
            let extension = file_type.extension();
            check_file_type_association_name(extension)?;
            if !names.insert(extension) {
                return Err(MsixError::FileTypeName {
                    name: extension.to_owned(),
                    reason: "two declared file types share it, and a package names each \
                             association once"
                        .to_owned(),
                });
            }
            write!(
                extensions,
                "        <uap:Extension Category=\"windows.fileTypeAssociation\">\n          \
                 <uap:FileTypeAssociation Name=\"{extension}\" \
                 desktop2:AllowSilentDefaultTakeOver=\"true\">\n            \
                 <uap:DisplayName>{name}</uap:DisplayName>\n            \
                 <uap:SupportedFileTypes>\n              \
                 <uap:FileType ContentType=\"{mime}\">.{extension}</uap:FileType>\n            \
                 </uap:SupportedFileTypes>\n          \
                 </uap:FileTypeAssociation>\n        \
                 </uap:Extension>\n",
                extension = xml_escape(extension),
                name = xml_escape(file_type.name()),
                mime = xml_escape(file_type.mime()),
            )
            .expect("BUG: writing to a String does not fail");
        }
        Ok(Self(extensions))
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Refuse `name` unless it is a `FileTypeAssociation` name: 1 to 64
/// characters, none upper case or a space.
fn check_file_type_association_name(name: &str) -> Result<(), MsixError> {
    let refuse = |reason: &str| MsixError::FileTypeName {
        name: name.to_owned(),
        reason: reason.to_owned(),
    };
    if !(1..=MAX_FILE_TYPE_ASSOCIATION_CHARS).contains(&name.chars().count()) {
        return Err(refuse(
            "a file type association's name is 1 to 64 characters",
        ));
    }
    if name.chars().any(|c| c.is_uppercase() || c.is_whitespace()) {
        return Err(refuse(
            "a file type association's name is lower case, without spaces",
        ));
    }
    Ok(())
}

/// What `AppxManifest.xml` states.
pub(crate) struct ManifestFacts<'a> {
    pub(crate) identity: &'a Identity,
    /// The name the application is shown by (`[app] display_name`, else
    /// `[app] name`).
    pub(crate) shown_name: &'a str,
    /// The executable's file name at the layout's root.
    pub(crate) executable: &'a str,
    /// What the application opens.
    pub(crate) extensions: &'a Extensions,
}

/// `AppxManifest.xml` of a desktop application: one full-trust
/// `Application`, its logos under `Assets\`, and an `Extensions` element
/// only when the application opens a URL scheme or a file type. Every value
/// is escaped as an XML attribute or text.
pub(crate) fn appx_manifest(facts: &ManifestFacts<'_>) -> String {
    let identity = facts.identity;
    let publisher_display_name = match &identity.publisher {
        PackagePublisher::Declared(publisher) => publisher.common_name(),
        PackagePublisher::Test => facts.shown_name,
    };
    let shown = xml_escape(facts.shown_name);
    let mut manifest = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <Package\n  \
         xmlns=\"http://schemas.microsoft.com/appx/manifest/foundation/windows10\"\n  \
         xmlns:uap=\"http://schemas.microsoft.com/appx/manifest/uap/windows10\"\n  \
         xmlns:desktop2=\"http://schemas.microsoft.com/appx/manifest/desktop/windows10/2\"\n  \
         xmlns:rescap=\"http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities\"\n  \
         IgnorableNamespaces=\"uap desktop2 rescap\">\n  \
         <Identity Name=\"{name}\" Publisher=\"{publisher}\" Version=\"{version}\" \
         ProcessorArchitecture=\"{architecture}\"/>\n  \
         <Properties>\n    \
         <DisplayName>{shown}</DisplayName>\n    \
         <PublisherDisplayName>{publisher_display_name}</PublisherDisplayName>\n    \
         <Logo>{store_logo}</Logo>\n  \
         </Properties>\n  \
         <Dependencies>\n    \
         <TargetDeviceFamily Name=\"Windows.Desktop\" MinVersion=\"{MIN_WINDOWS_VERSION}\" \
         MaxVersionTested=\"{MAX_WINDOWS_VERSION_TESTED}\"/>\n  \
         </Dependencies>\n  \
         <Resources>\n    \
         <Resource Language=\"en-us\"/>\n  \
         </Resources>\n  \
         <Applications>\n    \
         <Application Id=\"App\" Executable=\"{executable}\" \
         EntryPoint=\"Windows.FullTrustApplication\">\n      \
         <uap:VisualElements DisplayName=\"{shown}\" Description=\"{shown}\" \
         BackgroundColor=\"transparent\" Square150x150Logo=\"{square150}\" \
         Square44x44Logo=\"{square44}\"/>\n",
        name = xml_escape(&identity.name),
        publisher = xml_escape(&identity.publisher()),
        version = xml_escape(&identity.version),
        architecture = identity.architecture.as_str(),
        publisher_display_name = xml_escape(publisher_display_name),
        store_logo = xml_escape(&Logo::Store.manifest_path()),
        executable = xml_escape(facts.executable),
        square150 = xml_escape(&Logo::Square150.manifest_path()),
        square44 = xml_escape(&Logo::Square44.manifest_path()),
    );
    if !facts.extensions.is_empty() {
        manifest.push_str("      <Extensions>\n");
        manifest.push_str(&facts.extensions.0);
        manifest.push_str("      </Extensions>\n");
    }
    manifest.push_str(
        "    </Application>\n  \
         </Applications>\n  \
         <Capabilities>\n    \
         <rescap:Capability Name=\"runFullTrust\"/>\n  \
         </Capabilities>\n\
         </Package>\n",
    );
    manifest
}
