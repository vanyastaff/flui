//! How a bundle is signed: resolved from `[signing.apple]` before the build
//! compiles, run once the bundle is staged, and listed by `--dry-run`.

use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::codesign::{
    CodeItem, MAX_NESTING, decode_profile_args, embedded_profile, nested_code, nested_code_places,
    shell_line, sign_args, verify_args,
};
use super::entitlements::Entitlements;
use super::identity::{NameMatch, certificate_named, keychain_identities};
use super::profile::ProvisioningProfile;
use super::{Error, Identity, Settings, Signature, TeamId};
use crate::build::apple_opening::ApplePlatform;
use crate::build::error::{BuildError, BuildResult};
use crate::build::platform::{AppBundle, BuilderContext};
use crate::build::staging::{RunTool, ToolRunner};
use crate::build::toolchain::cargo;
use crate::declarations::{Build, Declarations};

/// The most bytes a provisioning profile file is read with. A profile is
/// tens of kilobytes; a larger file is refused before it is decoded.
pub(super) const MAX_PROFILE_BYTES: u64 = 1024 * 1024;

/// The bundle a plan signs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BundlePlatform {
    /// An iOS device's.
    Ios,
    /// The iOS Simulator's.
    IosSimulator,
    /// A Mac's.
    Macos,
}

impl BundlePlatform {
    /// The platform of an iOS application built for `triple`.
    #[must_use]
    pub(crate) fn of_ios_triple(triple: &str) -> Self {
        if triple.ends_with("-sim") || triple.starts_with("x86_64-") {
            Self::IosSimulator
        } else {
            Self::Ios
        }
    }

    fn apple(self) -> ApplePlatform {
        match self {
            Self::Ios | Self::IosSimulator => ApplePlatform::Ios,
            Self::Macos => ApplePlatform::Macos,
        }
    }

    /// The key of this platform's profile in `[signing.apple]`.
    fn profile_key(self) -> &'static str {
        match self {
            Self::Ios | Self::IosSimulator => "ios_profile",
            Self::Macos => "macos_profile",
        }
    }
}

/// Whether a plan is for a build or for `--dry-run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A build that signs: a host without `codesign` and `security` is
    /// refused, and on a host with them the profile is decoded and checked.
    Build,
    /// `--dry-run`, which signs nothing: any host resolves the plan, and the
    /// profile is decoded and checked only on a host that has `security`.
    DryRun,
}

/// What reading the profile file at a path found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProfileFile {
    /// At most [`MAX_PROFILE_BYTES`] and one more byte of the regular file.
    Read(Vec<u8>),
    /// Nothing is at the path.
    Missing,
    /// What is at the path is not a regular file: a directory, a FIFO, a
    /// device.
    NotAFile,
}

/// Reads the profile file at a path ([`ProfileFile`]).
pub(crate) type ReadProfile<'a> = dyn Fn(&Path) -> std::io::Result<ProfileFile> + 'a;

/// Runs `security cms -D` over a profile's bytes: the property list it
/// prints, or what the tool wrote when it fails.
pub(crate) type DecodeProfile<'a> = dyn Fn(&[u8]) -> Result<Vec<u8>, String> + 'a;

/// Runs `security find-identity -v -p codesigning`: what it prints, or
/// what it wrote when it fails.
pub(crate) type ListIdentities<'a> = dyn Fn() -> Result<Vec<u8>, String> + 'a;

/// What a plan reads the time from: the system's clock in a build, a fixed
/// instant in a test, so no test depends on the day it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Clock {
    /// `SystemTime::now`.
    System,
    /// Always this instant.
    #[cfg(test)]
    Fixed(SystemTime),
}

impl Clock {
    fn now(self) -> SystemTime {
        match self {
            Self::System => SystemTime::now(),
            #[cfg(test)]
            Self::Fixed(instant) => instant,
        }
    }
}

/// What a plan is resolved from. `host_signs` says whether this host has
/// `codesign` and `security`; `read_profile` reads the profile file
/// ([`ProfileFile`]), `decode` runs `security cms -D` over the bytes read,
/// and `list_identities` lists the keychain's signing identities, so a test
/// states all three; `clock` is what the profile's expiry is checked
/// against, now and again when the plan signs.
pub(crate) struct Request<'a> {
    pub(crate) platform: BundlePlatform,
    pub(crate) settings: Option<&'a Settings>,
    pub(crate) project_dir: &'a Path,
    pub(crate) bundle_identifier: &'a str,
    pub(crate) declarations: &'a Declarations,
    pub(crate) mode: Mode,
    pub(crate) host_signs: bool,
    pub(crate) read_profile: &'a ReadProfile<'a>,
    pub(crate) decode: &'a DecodeProfile<'a>,
    pub(crate) list_identities: &'a ListIdentities<'a>,
    pub(crate) clock: Clock,
}

/// How a bundle is signed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    /// What the expiry is checked against at resolution and at signing.
    clock: Clock,
    platform: BundlePlatform,
    signer: Signer,
}

/// What signs the bundle.
#[derive(Debug, Clone, PartialEq)]
enum Signer {
    /// Nothing.
    Unsigned,
    /// `codesign --sign -`.
    AdHoc,
    /// A certificate in the keychain, with the profile that allows it when
    /// `flui.toml` names one.
    Certificate {
        identity: Identity,
        profile: Option<Box<Profile>>,
    },
}

/// The profile a certificate signs with.
#[derive(Debug, Clone, PartialEq)]
struct Profile {
    team: TeamId,
    /// The file `flui.toml` names, resolved against the project.
    source: PathBuf,
    /// The file's bytes, read once: the ones decoded and checked, and the
    /// ones the bundle embeds.
    bytes: Vec<u8>,
    /// What it states and the certificate checked against it, read on a
    /// host that signs; `None` in a dry run on a host that cannot decode it.
    decoded_profile: Option<DecodedProfile>,
}

/// A decoded profile and the certificate that signs with it.
#[derive(Debug, Clone, PartialEq)]
struct DecodedProfile {
    profile: ProvisioningProfile,
    /// The upper-case SHA-1 of the certificate that signs: the hash
    /// `identity` names, or the one the keychain holds under its common
    /// name, as `codesign` finds it.
    certificate: String,
}

/// What `--dry-run` shows of a plan.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Description {
    /// How the bundle will be signed.
    pub(crate) signing: Signature,
    /// The path the bundle is published at. The build stages and signs it
    /// in a scratch directory beside that path and moves it there once
    /// `codesign --verify` passes; the commands below show this path.
    pub(crate) bundle: PathBuf,
    /// The file name of the entitlements `codesign` is given, a file the
    /// build writes in the scratch directory.
    pub(crate) entitlements_file: Option<String>,
    /// The entitlements, as the XML property list written to that file.
    pub(crate) entitlements: Option<String>,
    /// What runs before the build compiles: the profile file read once,
    /// and `security cms -D` over a temporary copy of the bytes read, the
    /// ones checked here and written into the bundle.
    pub(crate) before_compile: Vec<String>,
    /// Where the build looks for nested code once the bundle is staged,
    /// each line a place and the command each item found there is signed
    /// with before the bundle, the item shown as `<item>`.
    pub(crate) nested_code: Vec<String>,
    /// The commands that sign the bundle itself once its nested code is
    /// signed, in order.
    pub(crate) after_staging: Vec<String>,
    /// What else the build says of its signature.
    pub(crate) notes: Vec<String>,
}

/// One step of signing a staged bundle.
enum Step<'a> {
    /// The profile's bytes written into the bundle, before any signature
    /// seals it; `source` is the file they were read from.
    EmbedProfile {
        source: &'a Path,
        bytes: &'a [u8],
        to: PathBuf,
    },
    /// A tool run.
    Run {
        program: &'static str,
        args: Vec<OsString>,
    },
}

impl Step<'_> {
    fn shell_line(&self) -> String {
        match self {
            Self::EmbedProfile { source, to, .. } => format!(
                "write the bytes read from {} to {}",
                source.display(),
                to.display()
            ),
            Self::Run { program, args } => shell_line(program, args),
        }
    }
}

impl Plan {
    /// The plan of a build that names no signing: a Simulator bundle ad hoc,
    /// any other unsigned.
    #[must_use]
    pub(crate) fn unconfigured(platform: BundlePlatform) -> Self {
        Self {
            platform,
            clock: Clock::System,
            signer: if platform == BundlePlatform::IosSimulator {
                Signer::AdHoc
            } else {
                Signer::Unsigned
            },
        }
    }

    /// The plan `request` asks for.
    ///
    /// # Errors
    ///
    /// Each refusal of the module documentation, in the order of the keys,
    /// the profile file, the host, then what the profile allows.
    pub(crate) fn resolve(request: &Request<'_>) -> Result<Self, Error> {
        let platform = request.platform;
        let key = platform.profile_key();
        let settings = request.settings.cloned().unwrap_or_default();
        let named_profile = match platform {
            BundlePlatform::Ios | BundlePlatform::IosSimulator => settings.ios_profile.clone(),
            BundlePlatform::Macos => settings.macos_profile.clone(),
        };
        let unsigned = Self::unconfigured(platform);
        if platform == BundlePlatform::IosSimulator {
            return Ok(unsigned);
        }
        let identity = match settings.identity {
            None if named_profile.is_some() => return Err(Error::ProfileWithoutIdentity { key }),
            None => return Ok(unsigned),
            Some(identity) => identity,
        };
        if let (Some(named), Some(team)) = (identity.named_team(), &settings.team)
            && named != team.as_str()
        {
            return Err(Error::IdentityOfOtherTeam {
                named: named.to_owned(),
                team: team.clone(),
            });
        }
        let needs_host = |request: &Request<'_>| {
            if request.host_signs || request.mode == Mode::DryRun {
                Ok(())
            } else {
                Err(Error::NeedsMacos)
            }
        };
        let named_profile = match (&identity, named_profile, platform) {
            (Identity::AdHoc, _, BundlePlatform::Ios) => return Err(Error::AdHocDevice),
            (Identity::AdHoc, Some(_), _) => return Err(Error::AdHocWithProfile { key }),
            (Identity::AdHoc, None, _) => {
                needs_host(request)?;
                return Ok(Self {
                    platform,
                    clock: request.clock,
                    signer: Signer::AdHoc,
                });
            }
            (Identity::Certificate(_), None, BundlePlatform::Ios) => {
                return Err(Error::DeviceNeedsProfile);
            }
            (Identity::Certificate(_), None, _) => {
                let domains = domain_list(request.declarations);
                if !domains.is_empty() {
                    return Err(Error::DomainsNeedProfile {
                        domains: domains.join(", "),
                    });
                }
                needs_host(request)?;
                return Ok(Self {
                    platform,
                    clock: request.clock,
                    signer: Signer::Certificate {
                        identity,
                        profile: None,
                    },
                });
            }
            (Identity::Certificate(_), Some(named), _) => named,
        };
        let team = settings.team.ok_or(Error::ProfileWithoutTeam { key })?;
        let source = request.project_dir.join(named_profile);
        let bytes = match (request.read_profile)(&source) {
            Ok(ProfileFile::Read(bytes)) => bytes,
            Ok(ProfileFile::Missing) => return Err(Error::ProfileMissing { key, path: source }),
            Ok(ProfileFile::NotAFile) => return Err(Error::ProfileNotAFile { key, path: source }),
            Err(error) => {
                return Err(Error::ProfileUnreadable {
                    path: source,
                    reason: error.to_string(),
                });
            }
        };
        if u64::try_from(bytes.len()).map_or(true, |length| length > MAX_PROFILE_BYTES) {
            return Err(Error::ProfileTooLarge {
                path: source,
                limit: MAX_PROFILE_BYTES,
            });
        }
        needs_host(request)?;
        let decoded_profile = if request.host_signs {
            let plist = (request.decode)(&bytes).map_err(|reason| Error::Undecodable {
                path: source.clone(),
                reason,
            })?;
            let profile =
                ProvisioningProfile::try_new(&plist, platform.apple()).map_err(|refusal| {
                    Error::Profile {
                        path: source.clone(),
                        refusal,
                    }
                })?;
            Some(DecodedProfile {
                profile,
                certificate: signing_certificate(&identity, request.list_identities)?,
            })
        } else {
            None
        };
        let plan = Self {
            platform,
            clock: request.clock,
            signer: Signer::Certificate {
                identity,
                profile: Some(Box::new(Profile {
                    team,
                    source,
                    bytes,
                    decoded_profile,
                })),
            },
        };
        plan.check_profile(request.bundle_identifier, request.declarations)?;
        Ok(plan)
    }

    /// The App ID prefix of the profile this plan decoded, the one its
    /// entitlements and each domain's `apple-app-site-association` name the
    /// application under; `None` without a decoded profile.
    #[must_use]
    pub(crate) fn app_id_prefix(&self) -> Option<&str> {
        match &self.signer {
            Signer::Certificate {
                profile: Some(profile),
                ..
            } => profile
                .decoded_profile
                .as_ref()
                .map(|decoded_profile| decoded_profile.profile.app_id_prefix()),
            _ => None,
        }
    }

    /// How a bundle signed by this plan is reported.
    #[must_use]
    pub(crate) fn signing(&self) -> Signature {
        match self.signer {
            Signer::Unsigned => Signature::Unsigned,
            Signer::AdHoc => Signature::AdHoc,
            Signer::Certificate { .. } => Signature::Signed,
        }
    }

    /// Why App Store Connect takes no archive of the bundle this plan signs;
    /// `None` when its profile is an App Store one, or was not decoded, as in
    /// a dry run off macOS.
    fn store_remark(&self) -> Option<String> {
        const TAKES: &str = "App Store Connect takes an archive signed with a distribution certificate and an \
             App Store profile";
        match &self.signer {
            Signer::Unsigned | Signer::AdHoc | Signer::Certificate { profile: None, .. } => Some(
                format!("The bundle carries no provisioning profile: {TAKES}"),
            ),
            Signer::Certificate {
                profile: Some(profile),
                ..
            } => (!profile
                .decoded_profile
                .as_ref()?
                .profile
                .is_for_the_app_store())
            .then(|| {
                format!(
                    "The profile {} allows devices, not the App Store: {TAKES}",
                    profile.source.display()
                )
            }),
        }
    }

    /// What the build says of the bundle `bundle_identifier` signed by this
    /// plan, when there is something to say: a bundle it does not sign with
    /// a certificate is unsigned or ad hoc, and the links of the associated
    /// domains `declarations` declares do not open it; a bundle signed under
    /// a profile whose App ID prefix is not the team is named by that
    /// prefix in each domain's `apple-app-site-association`.
    #[must_use]
    pub(crate) fn remark(
        &self,
        bundle_identifier: &str,
        declarations: &Declarations,
    ) -> Option<String> {
        let domains = domain_list(declarations);
        let universal_links = if domains.is_empty() {
            String::new()
        } else {
            format!(
                "; the links of its associated domains ({}) do not open it until it is signed \
                 with a certificate and a profile that allows them",
                domains.join(", ")
            )
        };
        match (&self.signer, self.platform) {
            (Signer::Unsigned, _) => Some(format!(
                "No [signing.apple] identity in flui.toml: the bundle is not signed{universal_links}"
            )),
            (Signer::AdHoc, BundlePlatform::IosSimulator) if !domains.is_empty() => Some(format!(
                "The Simulator bundle is signed ad hoc, without the device's entitlements{universal_links}"
            )),
            (Signer::AdHoc, _) if !domains.is_empty() => {
                Some(format!("The bundle is signed ad hoc{universal_links}"))
            }
            (
                Signer::Certificate {
                    profile: Some(profile),
                    ..
                },
                _,
            ) if !domains.is_empty() => {
                let prefix = profile.decoded_profile.as_ref()?.profile.app_id_prefix();
                (prefix != profile.team.as_str()).then(|| {
                    format!(
                        "The profile's App ID prefix is {prefix}, not the team {}: the \
                         apple-app-site-association of {} names the application as \
                         {prefix}.{bundle_identifier}, the entry `flui doctor --domains` looks \
                         for on a Mac, where it reads the profile",
                        profile.team,
                        domains.join(", ")
                    )
                })
            }
            _ => None,
        }
    }

    /// The entitlements a bundle signed by this plan claims; `None` when it
    /// claims none (unsigned, ad hoc, or a Mac certificate without a profile).
    /// Off a host that decodes the profile, the App ID prefix is the team and
    /// `get-task-allow` is left out.
    fn entitlements(
        &self,
        bundle_identifier: &str,
        declarations: &Declarations,
    ) -> Option<Entitlements> {
        let Signer::Certificate {
            profile: Some(profile),
            ..
        } = &self.signer
        else {
            return None;
        };
        let platform = self.platform.apple();
        let (prefix, get_task_allow) = profile.decoded_profile.as_ref().map_or(
            (profile.team.as_str(), None),
            |decoded_profile| {
                (
                    decoded_profile.profile.app_id_prefix(),
                    decoded_profile.profile.get_task_allow(platform),
                )
            },
        );
        Some(Entitlements::new(
            platform,
            prefix,
            bundle_identifier,
            &profile.team,
            get_task_allow,
            declarations,
        ))
    }

    /// Whether the decoded profile allows what the bundle claims now, by
    /// the plan's clock; nothing to check without a decoded profile.
    fn check_profile(
        &self,
        bundle_identifier: &str,
        declarations: &Declarations,
    ) -> Result<(), Error> {
        let (
            Signer::Certificate {
                profile: Some(profile),
                ..
            },
            Some(entitlements),
        ) = (
            &self.signer,
            self.entitlements(bundle_identifier, declarations),
        )
        else {
            return Ok(());
        };
        let Some(decoded_profile) = &profile.decoded_profile else {
            return Ok(());
        };
        decoded_profile
            .profile
            .check(
                self.platform.apple(),
                &profile.team,
                &decoded_profile.certificate,
                &entitlements,
                self.clock.now(),
            )
            .map_err(|refusal| Error::Profile {
                path: profile.source.clone(),
                refusal,
            })
    }

    /// The identity that signs, `None` for an unsigned plan.
    pub(super) fn identity(&self) -> Option<&Identity> {
        match &self.signer {
            Signer::Unsigned => None,
            Signer::AdHoc => Some(&Identity::AdHoc),
            Signer::Certificate { identity, .. } => Some(identity),
        }
    }

    /// The steps that sign `bundle` itself once its nested code is signed,
    /// the entitlements passed as `entitlements_file`.
    fn steps(&self, bundle: &Path, entitlements_file: Option<&Path>) -> Vec<Step<'_>> {
        let platform = self.platform.apple();
        let Some(identity) = self.identity() else {
            return Vec::new();
        };
        let mut steps = Vec::new();
        if let Signer::Certificate {
            profile: Some(profile),
            ..
        } = &self.signer
        {
            steps.push(Step::EmbedProfile {
                source: &profile.source,
                bytes: &profile.bytes,
                to: embedded_profile(bundle, platform),
            });
        }
        steps.push(Step::Run {
            program: "codesign",
            args: sign_args(
                identity,
                platform,
                bundle,
                CodeItem::Bundle {
                    entitlements: entitlements_file,
                },
            ),
        });
        steps.push(Step::Run {
            program: "codesign",
            args: verify_args(bundle),
        });
        steps
    }

    /// The name of the entitlements file of `bundle`: `<Name>.entitlements`.
    fn entitlements_file_name(bundle: &Path) -> String {
        let stem = bundle
            .file_stem()
            .map_or(std::borrow::Cow::Borrowed("bundle"), |stem| {
                stem.to_string_lossy()
            });
        format!("{stem}.entitlements")
    }

    /// Sign the staged `bundle`: check the profile again against what the
    /// bundle claims, write the entitlements into `scratch`, write the
    /// profile's bytes into the bundle, sign each item of nested code, then
    /// the bundle, and verify it, through `run`, which returns a failing
    /// tool's output as its error. Every path `codesign` is given is
    /// absolute, so none is read as an option.
    ///
    /// # Errors
    ///
    /// The profile was not decoded or no longer allows the bundle; a path
    /// cannot be made absolute; the entitlements or the profile cannot be
    /// written; a tool fails.
    pub(crate) fn sign(
        &self,
        bundle: &Path,
        bundle_identifier: &str,
        declarations: &Declarations,
        scratch: &Path,
        run: &mut RunTool<'_>,
    ) -> BuildResult<()> {
        if let Signer::Certificate {
            profile: Some(profile),
            ..
        } = &self.signer
            && profile.decoded_profile.is_none()
        {
            return Err(BuildError::from(Error::NeedsMacos));
        }
        let Some(identity) = self.identity() else {
            return Ok(());
        };
        self.check_profile(bundle_identifier, declarations)?;
        let bundle = std::path::absolute(bundle)?;
        let scratch = std::path::absolute(scratch)?;
        let entitlements_file = match self.entitlements(bundle_identifier, declarations) {
            Some(entitlements) => {
                let file = scratch.join(Self::entitlements_file_name(&bundle));
                std::fs::write(&file, entitlements.to_plist())?;
                Some(file)
            }
            None => None,
        };
        let platform = self.platform.apple();
        let mut steps = Vec::new();
        let mut bundle_steps = self.steps(&bundle, entitlements_file.as_deref());
        // The profile goes in before any signature seals a directory of the
        // bundle.
        if matches!(bundle_steps.first(), Some(Step::EmbedProfile { .. })) {
            steps.push(bundle_steps.remove(0));
        }
        for item in nested_code(&bundle, platform)? {
            steps.push(Step::Run {
                program: "codesign",
                args: sign_args(identity, platform, &item.path, item.kind),
            });
        }
        steps.extend(bundle_steps);
        for step in steps {
            match step {
                Step::EmbedProfile { bytes, to, .. } => std::fs::write(&to, bytes)?,
                Step::Run { program, args } => {
                    run(program, &args)?;
                }
            }
        }
        Ok(())
    }

    /// What `--dry-run` shows of signing the bundle published at `bundle`.
    #[must_use]
    pub(crate) fn describe(
        &self,
        bundle: &Path,
        bundle_identifier: &str,
        declarations: &Declarations,
    ) -> Description {
        let bundle = std::path::absolute(bundle).unwrap_or_else(|_| bundle.to_path_buf());
        let entitlements = self.entitlements(bundle_identifier, declarations);
        let entitlements_file = entitlements
            .as_ref()
            .map(|_| Self::entitlements_file_name(&bundle));
        let mut before_compile = Vec::new();
        let mut notes = Vec::new();
        if let Signer::Certificate {
            profile: Some(profile),
            identity,
        } = &self.signer
        {
            before_compile.push(format!(
                "read {}, refused past {MAX_PROFILE_BYTES} bytes",
                profile.source.display()
            ));
            // `security` decodes a copy of the bytes read, in a file of its
            // own, never the path `flui.toml` names.
            let mut decode = decode_profile_args(Path::new("copy"));
            decode.pop();
            before_compile.push(format!(
                "{} <a temporary file holding the bytes read>",
                shell_line("security", &decode)
            ));
            if let Some(name) = identity.common_name() {
                // The certificate `codesign` finds under the name, whose hash
                // the profile must list.
                before_compile.push(format!(
                    "security find-identity -v -p codesigning, to find the one certificate \
                     whose common name contains {}",
                    shell_line("", &[OsString::from(name)]).trim_start()
                ));
            }
            if profile.decoded_profile.is_none() {
                let certificate = if identity.common_name().is_some() {
                    ", where the certificate `identity` names is found in the keychain and \
                     checked against the profile"
                } else {
                    ""
                };
                notes.push(format!(
                    "The profile is decoded and checked only on macOS{certificate}: the \
                     entitlements show the team as the App ID prefix and leave out the profile's \
                     get-task-allow"
                ));
            }
        }
        let remark = self.remark(bundle_identifier, declarations);
        // The remark of a Simulator bundle with domains says this already.
        if self.platform == BundlePlatform::IosSimulator && remark.is_none() {
            notes.push(
                "A Simulator bundle is signed ad hoc, without the device's entitlements".to_owned(),
            );
        }
        notes.extend(remark);
        let platform = self.platform.apple();
        if platform == ApplePlatform::Macos && self.identity().is_some() {
            notes.push(format!(
                "Each item found is searched first the same way, its code signed before it, at \
                 most {MAX_NESTING} levels down: a framework's Versions/*/Frameworks, PlugIns and \
                 Helpers, a nested bundle's own Contents places; no symbolic link is followed"
            ));
        }
        let nested_code = self.identity().map_or_else(Vec::new, |identity| {
            nested_code_places(platform)
                .iter()
                .map(|(place, extensions, kind)| {
                    let patterns: Vec<String> = extensions
                        .iter()
                        .map(|extension| format!("{place}/*.{extension}"))
                        .collect();
                    // The command less its last argument, the item, which is shown as
                    // `<item>`.
                    let mut args = sign_args(identity, platform, Path::new("item"), *kind);
                    args.pop();
                    format!(
                        "{}: {} <item>",
                        patterns.join(", "),
                        shell_line("codesign", &args)
                    )
                })
                .collect()
        });
        let after_staging = self
            .steps(&bundle, entitlements_file.as_deref().map(Path::new))
            .iter()
            .map(Step::shell_line)
            .collect();
        Description {
            signing: self.signing(),
            bundle,
            entitlements_file,
            entitlements: entitlements.as_ref().map(Entitlements::to_plist),
            before_compile,
            nested_code,
            after_staging,
            notes,
        }
    }
}

/// The associated domains `declarations` declares, as text.
fn domain_list(declarations: &Declarations) -> Vec<String> {
    declarations
        .associated_domains()
        .map(|(domain, _)| domain.to_string())
        .collect()
}

impl Description {
    /// The description as the lines `flui build --dry-run` prints.
    #[must_use]
    pub(crate) fn to_text(&self) -> String {
        let mut text = format!(
            "Bundle: {} (staged and signed in a scratch directory beside it, then moved there)\n\
             Signing: {}\n",
            self.bundle.display(),
            self.signing
        );
        let mut list = |title: &str, lines: &[String]| {
            if !lines.is_empty() {
                text.push_str(title);
                text.push_str(":\n");
                for line in lines {
                    text.push_str("  ");
                    text.push_str(line);
                    text.push('\n');
                }
            }
        };
        list(
            "Before the build compiles, the profile read once (these bytes are checked and \
             embedded)",
            &self.before_compile,
        );
        list(
            "Once the bundle is staged, each nested code item found at these places is signed \
             first",
            &self.nested_code,
        );
        list(
            "Then the bundle, shown at the path it is published at",
            &self.after_staging,
        );
        list("Notes", &self.notes);
        if let (Some(file), Some(plist)) = (&self.entitlements_file, &self.entitlements) {
            text.push_str(file);
            text.push_str(", written in the scratch directory:\n");
            text.push_str(plist);
        }
        text
    }
}

/// A plan with the bundle it signs and the declarations its entitlements
/// come from.
pub(crate) struct BundlePlan {
    pub(crate) plan: Plan,
    pub(crate) bundle: AppBundle,
    pub(crate) declarations: Declarations,
    /// Whether this host has `codesign` and `security`, which run the plan.
    pub(crate) host_signs: bool,
}

impl BundlePlan {
    /// The plan of the bundle `ctx` builds for `triple` on `platform`, as
    /// `settings` (the project's `[signing.apple]`) asks, read before
    /// anything compiles: the member cargo selects, what the crates it links
    /// declare, the profile read once, and on macOS decoded and checked.
    ///
    /// # Errors
    ///
    /// The member cannot be selected or its declarations read; an [`Error`]
    /// of [`Plan::resolve`].
    pub(crate) async fn resolve(
        ctx: &BuilderContext,
        platform: BundlePlatform,
        triple: &str,
        settings: Option<&Settings>,
        mode: Mode,
    ) -> BuildResult<Self> {
        let selected = cargo::select_target(&ctx.workspace_root, &ctx.target).await?;
        let package = selected.built_package();
        let declarations = Declarations::collect(
            Build::at(&ctx.workspace_root).of_built(Some(&package)),
            &[triple],
        )?;
        let bundle = ctx.bundle.clone().unwrap_or_else(|| {
            AppBundle::new(
                &package.name,
                crate::app_id::AppId::unconfigured(&package.name).apple_bundle_id(),
            )
        });
        let host_signs = cfg!(target_os = "macos");
        let plan = Plan::resolve(&Request {
            platform,
            settings,
            project_dir: &ctx.workspace_root,
            bundle_identifier: &bundle.identifier,
            declarations: &declarations,
            mode,
            host_signs,
            read_profile: &read_profile,
            decode: &decode_profile,
            list_identities: &list_identities,
            clock: Clock::System,
        })?;
        Ok(Self {
            plan,
            bundle,
            declarations,
            host_signs,
        })
    }

    /// What `--dry-run` shows: the bundle at its place in `ctx`'s output,
    /// and, on a host without `codesign`, that its commands run only on a
    /// Mac.
    #[must_use]
    pub(crate) fn describe(&self, output_dir: &Path) -> Description {
        let mut description = self.plan.describe(
            &output_dir.join(format!("{}.app", self.bundle.name)),
            &self.bundle.identifier,
            &self.declarations,
        );
        if !self.host_signs && !description.after_staging.is_empty() {
            description.notes.push(
                "This host has no `codesign`: the commands run on a Mac, and a build here is \
                 refused before it compiles"
                    .to_owned(),
            );
        }
        description
    }

    /// Why App Store Connect takes no archive of the bundle this plan signs,
    /// when it is known not to.
    #[must_use]
    pub(crate) fn store_remark(&self) -> Option<String> {
        self.plan.store_remark()
    }

    /// What the build says of the bundle's signature, when there is
    /// something to say ([`Plan::remark`]).
    #[must_use]
    pub(crate) fn remark(&self) -> Option<String> {
        self.plan
            .remark(&self.bundle.identifier, &self.declarations)
    }
}

/// The App ID prefix of a decoded profile, with the `[signing.apple]` key
/// that names the profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfilePrefix {
    /// `ios_profile` or `macos_profile`.
    pub(crate) key: &'static str,
    /// The prefix of the profile's App ID.
    pub(crate) prefix: String,
}

/// The bundle whose profile names the App ID prefix of an application
/// built for both: the iOS one when `settings` names `ios_profile`, else
/// the Mac one when it names `macos_profile`.
fn prefixed_platform(settings: &Settings) -> Option<BundlePlatform> {
    if settings.ios_profile.is_some() {
        Some(BundlePlatform::Ios)
    } else if settings.macos_profile.is_some() {
        Some(BundlePlatform::Macos)
    } else {
        None
    }
}

/// The App ID prefix `flui build` signs `bundle_identifier` of the project
/// in `project_dir` under: that of the profile `settings` names
/// ([`prefixed_platform`]), read, decoded and checked by [`Plan::resolve`]
/// as a dry run on this host resolves it. `None` without a profile, off a
/// Mac, which decodes none, and when the plan is refused, which `flui build
/// --dry-run` reports.
#[must_use]
pub(crate) fn profile_app_id_prefix(
    settings: &Settings,
    project_dir: &Path,
    bundle_identifier: &str,
    declarations: &Declarations,
) -> Option<ProfilePrefix> {
    let platform = prefixed_platform(settings)?;
    let plan = Plan::resolve(&Request {
        platform,
        settings: Some(settings),
        project_dir,
        bundle_identifier,
        declarations,
        mode: Mode::DryRun,
        host_signs: cfg!(target_os = "macos"),
        read_profile: &read_profile,
        decode: &decode_profile,
        list_identities: &list_identities,
        clock: Clock::System,
    })
    .ok()?;
    Some(ProfilePrefix {
        key: platform.profile_key(),
        prefix: plan.app_id_prefix()?.to_owned(),
    })
}

/// What is at `path`: at most [`MAX_PROFILE_BYTES`] and one more byte of the
/// regular file there, so a larger file is seen to be one without being read
/// whole. What is there is asked before it is opened, so a FIFO is never
/// opened and waited on; on Unix the open is non-blocking as well, and the
/// opened handle is asked again, so a file swapped for a FIFO between the
/// two returns at once and is refused.
///
/// # Errors
///
/// The path cannot be inspected, or the file cannot be opened or read.
pub(super) fn read_profile(path: &Path) -> std::io::Result<ProfileFile> {
    match std::fs::metadata(path) {
        Ok(metadata) if !metadata.is_file() => return Ok(ProfileFile::NotAFile),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ProfileFile::Missing);
        }
        Err(error) => return Err(error),
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed());
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ProfileFile::Missing);
        }
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Ok(ProfileFile::NotAFile);
    }
    let mut bytes = Vec::new();
    file.take(MAX_PROFILE_BYTES + 1).read_to_end(&mut bytes)?;
    Ok(ProfileFile::Read(bytes))
}

/// The property list `security cms -D` decodes from a profile's `bytes`,
/// given to it in a file of their own so the bytes it decodes are the ones
/// read; or the tool's own output when it fails.
fn decode_profile(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    let copy = scratch.path().join("profile");
    std::fs::write(&copy, bytes).map_err(|error| error.to_string())?;
    ToolRunner::new(scratch.path(), None)
        .run("security", &decode_profile_args(&copy))
        .map_err(|error| error.to_string())
}

/// The signing identities of the keychain, as `security find-identity -v
/// -p codesigning` lists them: those `codesign` can sign with, each a
/// certificate with its key, valid now and allowed to sign code (TN3161).
fn list_identities() -> Result<Vec<u8>, String> {
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    ToolRunner::new(scratch.path(), None)
        .run(
            "security",
            &[
                OsString::from("find-identity"),
                OsString::from("-v"),
                OsString::from("-p"),
                OsString::from("codesigning"),
            ],
        )
        .map_err(|error| error.to_string())
}

/// The upper-case SHA-1 of the certificate `identity` signs with: the hash
/// it names, or the one certificate the keychain holds under its common
/// name, found as `codesign` finds it ([`certificate_named`]), so the
/// profile's `DeveloperCertificates` are checked whichever way `identity`
/// names it.
///
/// # Errors
///
/// The keychain cannot be listed, or its common name selects no
/// certificate or several, which `codesign` refuses too.
fn signing_certificate(identity: &Identity, list: &ListIdentities<'_>) -> Result<String, Error> {
    if let Some(sha1) = identity.sha1() {
        return Ok(sha1);
    }
    let name = identity
        .common_name()
        .expect("BUG: a certificate identity is a hash or a common name");
    let listed = list().map_err(|reason| Error::KeychainUnlisted { reason })?;
    let identities = keychain_identities(&String::from_utf8_lossy(&listed));
    certificate_named(name, &identities)
        .map(str::to_owned)
        .map_err(|unmatched| match unmatched {
            NameMatch::None => Error::IdentityNotInKeychain {
                name: name.to_owned(),
            },
            NameMatch::Several(matches) => Error::IdentityAmbiguous {
                name: name.to_owned(),
                matches: matches.join(", "),
            },
        })
}

#[cfg(test)]
mod tests;
