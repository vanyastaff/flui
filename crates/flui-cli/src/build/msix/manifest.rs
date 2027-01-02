//! `AppxManifest.xml`: what Windows reads of a package.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::Error;
use super::identity::{Identity, PackagePublisher};
use super::logo::Logo;
use crate::build::xml::xml_escape;
use crate::declarations::Declarations;
use crate::languages::{Language, Languages};

/// The build of the oldest Windows an MSIX package installs on by itself:
/// Windows 10 1809. FLUI's own floor (`platform-support.toml`) stays lower,
/// since an unpackaged application runs there and registers its schemes and
/// file types itself.
const FIRST_MSIX_BUILD: u32 = 17763;
/// The build of the newest Windows the manifest states it was tested on:
/// Windows 11 24H2.
const TESTED_BUILD: u32 = 26100;

/// The oldest Windows build a package installs on, where the application asks
/// for `floor` or newer.
pub(super) fn oldest_build(floor: u32) -> u32 {
    floor.max(FIRST_MSIX_BUILD)
}

/// The most characters `uap:Protocol`'s `Name` holds; the fewest is 2, which
/// [`UrlScheme`](crate::declarations::opening::UrlScheme) guarantees, as it
/// guarantees the lower case the name takes
/// (<https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-uap-protocol>).
pub(super) const MAX_PROTOCOL_CHARS: usize = 2048;

/// The `uap:Extension` elements of an application, one per URL scheme and
/// per file type it opens.
///
/// A file type's extension is its `uap:FileTypeAssociation` `Name`, which
/// takes 1 to 64 lower-case characters without a space
/// (<https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-uap-filetypeassociation>):
/// an extension of [`Declarations`] is 1 to 32 lower-case ASCII letters and
/// digits, and no two of its file types share one, so each name is unique
/// in the package as the manifest requires.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Extensions(String);

impl Extensions {
    /// The extensions of what `declarations` say the application opens.
    ///
    /// # Errors
    ///
    /// [`Error::ProtocolName`] for a URL scheme longer than
    /// [`MAX_PROTOCOL_CHARS`].
    pub(crate) fn try_new(declarations: &Declarations) -> Result<Self, Error> {
        let mut extensions = String::new();
        for (scheme, _) in declarations.url_schemes() {
            let scheme = scheme.as_str();
            // A scheme is ASCII, so bytes count its characters.
            if scheme.len() > MAX_PROTOCOL_CHARS {
                return Err(Error::ProtocolName {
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
        for (file_type, _) in declarations.file_types() {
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
                extension = xml_escape(file_type.extension()),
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

/// The `<Capabilities>` inner elements of `AppxManifest.xml`, rendered in the
/// XSD order Windows requires: standard `<Capability>`, restricted
/// `<rescap:Capability>` (always including `runFullTrust`), and
/// `<DeviceCapability>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Capabilities(String);

impl Capabilities {
    /// Build the `<Capabilities>` body from `declarations`.
    pub(crate) fn from_declarations(declarations: &Declarations) -> Self {
        let mut out = String::new();
        for (capability, _) in declarations.windows_capabilities() {
            writeln!(
                out,
                "    <Capability Name=\"{}\"/>",
                xml_escape(capability.as_str())
            )
            .expect("BUG: writing to a String does not fail");
        }
        let mut restricted = BTreeSet::new();
        restricted.insert("runFullTrust");
        for (capability, _) in declarations.windows_restricted_capabilities() {
            restricted.insert(capability.as_str());
        }
        for capability in restricted {
            writeln!(
                out,
                "    <rescap:Capability Name=\"{}\"/>",
                xml_escape(capability)
            )
            .expect("BUG: writing to a String does not fail");
        }
        for (capability, _) in declarations.windows_device_capabilities() {
            writeln!(
                out,
                "    <DeviceCapability Name=\"{}\"/>",
                xml_escape(capability.as_str())
            )
            .expect("BUG: writing to a String does not fail");
        }
        Self(out)
    }
}

/// What `AppxManifest.xml` states.
pub(crate) struct ManifestFacts<'a> {
    pub(crate) identity: &'a Identity,
    /// The name the application is shown by (`[app] display_name`, else
    /// `[app] name`).
    pub(crate) shown_name: &'a str,
    /// The executable's file name at the layout's root.
    pub(crate) executable: &'a str,
    /// The oldest Windows build the package installs on ([`oldest_build`]).
    pub(crate) oldest_build: u32,
    /// What the application opens.
    pub(crate) extensions: &'a Extensions,
    /// Declared Windows capabilities (`<Capabilities>` body).
    pub(crate) capabilities: &'a Capabilities,
    /// The languages the application speaks, which the Store lists; one that
    /// declares none states US English, since a package names a language.
    pub(crate) languages: Option<&'a Languages>,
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
    let mut resources = String::new();
    let mut resource = |language: &str| {
        resources.push_str("    <Resource Language=\"");
        resources.push_str(language);
        resources.push_str("\"/>\n");
    };
    match facts.languages {
        // The first is the package's default.
        Some(languages) => languages.iter().map(Language::as_str).for_each(resource),
        None => resource("en-us"),
    }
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
         <TargetDeviceFamily Name=\"Windows.Desktop\" MinVersion=\"10.0.{oldest_build}.0\" \
         MaxVersionTested=\"10.0.{tested_build}.0\"/>\n  \
         </Dependencies>\n  \
         <Resources>\n\
         {resources}  \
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
        oldest_build = facts.oldest_build,
        tested_build = TESTED_BUILD.max(facts.oldest_build),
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
         <Capabilities>\n",
    );
    manifest.push_str(&facts.capabilities.0);
    manifest.push_str(
        "  </Capabilities>\n\
         </Package>\n",
    );
    manifest
}
