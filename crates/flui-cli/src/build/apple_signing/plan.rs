//! How a bundle is signed: resolved from `[signing.apple]` before the build
//! compiles, run once the bundle is staged, and listed by `--dry-run`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::codesign::{
    decode_profile_args, embedded_profile, nested_code, shell_line, sign_args, verify_args,
};
use super::entitlements::Entitlements;
use super::profile::ProvisioningProfile;
use super::{BundleSigning, Error, Settings, SigningIdentity, TeamId};
use crate::build::apple_opening::ApplePlatform;
use crate::build::error::{BuildError, BuildResult};
use crate::build::platform::{AppBundle, BuilderContext};
use crate::build::util::cargo;
use crate::declarations::{Build, Declarations, Selection};

/// The most bytes a provisioning profile file is read with. A profile is
/// tens of kilobytes; a larger file is refused before it is decoded.
const MAX_PROFILE_BYTES: u64 = 1024 * 1024;

/// How long `security` and `codesign` may run.
const TOOL_TIMEOUT: Duration = Duration::from_secs(300);

/// Runs a tool with its arguments: its standard output, or the tool's own
/// output as the error when it fails.
pub(crate) type Runner<'a> = dyn FnMut(&str, &[OsString]) -> BuildResult<Vec<u8>> + 'a;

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

/// Whether a plan is for a build or for `--dry-run`, which runs no tool
/// that only macOS has and leaves the profile undecoded off macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Build,
    DryRun,
}

/// What a plan is resolved from. `host_signs` says whether this host has
/// `codesign` and `security`; `decode` runs `security cms -D` on a profile
/// and `profile_bytes` gives the length of the regular file at a path, so a
/// test states both.
pub(crate) struct Request<'a> {
    pub(crate) platform: BundlePlatform,
    pub(crate) settings: Option<&'a Settings>,
    pub(crate) project_dir: &'a Path,
    pub(crate) bundle_identifier: &'a str,
    pub(crate) declarations: &'a Declarations,
    pub(crate) mode: Mode,
    pub(crate) host_signs: bool,
    pub(crate) decode: &'a dyn Fn(&Path) -> Result<Vec<u8>, String>,
    pub(crate) profile_bytes: &'a dyn Fn(&Path) -> Option<u64>,
    pub(crate) now: SystemTime,
}

/// How a bundle is signed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    platform: BundlePlatform,
    signature: Signature,
}

#[derive(Debug, Clone, PartialEq)]
enum Signature {
    Unsigned,
    AdHoc,
    Certificate {
        identity: SigningIdentity,
        profile: Option<Box<Profile>>,
    },
}

/// The profile a certificate signs with.
#[derive(Debug, Clone, PartialEq)]
struct Profile {
    team: TeamId,
    /// The file `flui.toml` names, resolved against the project.
    source: PathBuf,
    /// What it states, read on a host that signs; `None` in a dry run on a
    /// host that cannot decode it.
    decoded: Option<ProvisioningProfile>,
}

/// What `--dry-run` shows of a plan.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Description {
    /// How the bundle will be signed.
    pub(crate) signing: BundleSigning,
    /// The bundle the commands sign.
    pub(crate) bundle: PathBuf,
    /// The file name the entitlements are passed to `codesign` as.
    pub(crate) entitlements_file: Option<String>,
    /// The entitlements, as the XML property list written to that file.
    pub(crate) entitlements: Option<String>,
    /// The commands run before the build compiles.
    pub(crate) before_compile: Vec<String>,
    /// The commands run once the bundle is staged, in order.
    pub(crate) after_staging: Vec<String>,
    /// What else the build says of its signature.
    pub(crate) notes: Vec<String>,
}

/// One step of signing a staged bundle.
enum Step {
    /// The profile copied into the bundle, before any signature seals it.
    CopyProfile { from: PathBuf, to: PathBuf },
    /// A tool run.
    Run {
        program: &'static str,
        args: Vec<OsString>,
    },
}

impl Step {
    fn shell_line(&self) -> String {
        match self {
            Self::CopyProfile { from, to } => shell_line(
                "cp",
                &[from.as_os_str().to_owned(), to.as_os_str().to_owned()],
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
            signature: if platform == BundlePlatform::IosSimulator {
                Signature::AdHoc
            } else {
                Signature::Unsigned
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
        let needs_host = |request: &Request<'_>| {
            if request.host_signs || request.mode == Mode::DryRun {
                Ok(())
            } else {
                Err(Error::NeedsMacos)
            }
        };
        let named_profile = match (&identity, named_profile, platform) {
            (SigningIdentity::AdHoc, _, BundlePlatform::Ios) => return Err(Error::AdHocDevice),
            (SigningIdentity::AdHoc, Some(_), _) => return Err(Error::AdHocWithProfile { key }),
            (SigningIdentity::AdHoc, None, _) => {
                needs_host(request)?;
                return Ok(Self {
                    platform,
                    signature: Signature::AdHoc,
                });
            }
            (SigningIdentity::Certificate(_), None, BundlePlatform::Ios) => {
                return Err(Error::DeviceNeedsProfile);
            }
            (SigningIdentity::Certificate(_), None, _) => {
                let domains: Vec<String> = request
                    .declarations
                    .associated_domains()
                    .map(|(domain, _)| domain.to_string())
                    .collect();
                if !domains.is_empty() {
                    return Err(Error::DomainsNeedProfile {
                        domains: domains.join(", "),
                    });
                }
                needs_host(request)?;
                return Ok(Self {
                    platform,
                    signature: Signature::Certificate {
                        identity,
                        profile: None,
                    },
                });
            }
            (SigningIdentity::Certificate(_), Some(named), _) => named,
        };
        let team = settings.team.ok_or(Error::ProfileWithoutTeam { key })?;
        let source = request.project_dir.join(named_profile);
        let Some(bytes) = (request.profile_bytes)(&source) else {
            return Err(Error::ProfileMissing { key, path: source });
        };
        if bytes > MAX_PROFILE_BYTES {
            return Err(Error::ProfileTooLarge {
                path: source,
                bytes,
                limit: MAX_PROFILE_BYTES,
            });
        }
        needs_host(request)?;
        let decoded = if request.host_signs {
            let plist = (request.decode)(&source).map_err(|reason| Error::Undecodable {
                path: source.clone(),
                reason,
            })?;
            let decoded =
                ProvisioningProfile::try_new(&plist, platform.apple()).map_err(|refusal| {
                    Error::Profile {
                        path: source.clone(),
                        refusal,
                    }
                })?;
            Some(decoded)
        } else {
            None
        };
        let plan = Self {
            platform,
            signature: Signature::Certificate {
                identity,
                profile: Some(Box::new(Profile {
                    team,
                    source,
                    decoded,
                })),
            },
        };
        plan.check_profile(request.bundle_identifier, request.declarations, request.now)?;
        Ok(plan)
    }

    /// How a bundle signed by this plan is reported.
    #[must_use]
    pub(crate) fn signing(&self) -> BundleSigning {
        match self.signature {
            Signature::Unsigned => BundleSigning::Unsigned,
            Signature::AdHoc => BundleSigning::AdHoc,
            Signature::Certificate { .. } => BundleSigning::Signed,
        }
    }

    /// What the build says of a bundle it does not sign with a certificate:
    /// that it is unsigned and, when the application declares associated
    /// domains, that their links do not open it.
    #[must_use]
    pub(crate) fn remark(&self, declarations: &Declarations) -> Option<String> {
        let domains: Vec<String> = declarations
            .associated_domains()
            .map(|(domain, _)| domain.to_string())
            .collect();
        let universal_links = if domains.is_empty() {
            String::new()
        } else {
            format!(
                "; the links of its associated domains ({}) do not open it until it is signed \
                 with a certificate and a profile that allows them",
                domains.join(", ")
            )
        };
        match (&self.signature, self.platform) {
            (Signature::Unsigned, _) => Some(format!(
                "No [signing.apple] identity in flui.toml: the bundle is not signed{universal_links}"
            )),
            (Signature::AdHoc, BundlePlatform::IosSimulator) if !domains.is_empty() => {
                Some(format!(
                    "The Simulator bundle is signed ad hoc, without the device's entitlements{universal_links}"
                ))
            }
            (Signature::AdHoc, _) if !domains.is_empty() => {
                Some(format!("The bundle is signed ad hoc{universal_links}"))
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
        let Signature::Certificate {
            profile: Some(profile),
            ..
        } = &self.signature
        else {
            return None;
        };
        let platform = self.platform.apple();
        let (prefix, get_task_allow) = profile
            .decoded
            .as_ref()
            .map_or((profile.team.as_str(), None), |decoded| {
                (decoded.app_id_prefix(), decoded.get_task_allow(platform))
            });
        Some(Entitlements::new(
            platform,
            prefix,
            bundle_identifier,
            &profile.team,
            get_task_allow,
            declarations,
        ))
    }

    /// Whether the decoded profile allows what the bundle claims at `now`;
    /// nothing to check without a decoded profile.
    fn check_profile(
        &self,
        bundle_identifier: &str,
        declarations: &Declarations,
        now: SystemTime,
    ) -> Result<(), Error> {
        let (
            Signature::Certificate {
                profile: Some(profile),
                ..
            },
            Some(entitlements),
        ) = (
            &self.signature,
            self.entitlements(bundle_identifier, declarations),
        )
        else {
            return Ok(());
        };
        let Some(decoded) = &profile.decoded else {
            return Ok(());
        };
        decoded
            .check(self.platform.apple(), &profile.team, &entitlements, now)
            .map_err(|refusal| Error::Profile {
                path: profile.source.clone(),
                refusal,
            })
    }

    /// The steps that sign `bundle`, its nested code `nested` first, the
    /// entitlements passed as `entitlements_file`.
    fn steps(
        &self,
        bundle: &Path,
        entitlements_file: Option<&Path>,
        nested: &[PathBuf],
    ) -> Vec<Step> {
        let platform = self.platform.apple();
        let (identity, profile) = match &self.signature {
            Signature::Unsigned => return Vec::new(),
            Signature::AdHoc => (&SigningIdentity::AdHoc, None),
            Signature::Certificate { identity, profile } => (identity, profile.as_deref()),
        };
        let mut steps = Vec::new();
        if let Some(profile) = profile {
            steps.push(Step::CopyProfile {
                from: profile.source.clone(),
                to: embedded_profile(bundle, platform),
            });
        }
        for item in nested {
            steps.push(Step::Run {
                program: "codesign",
                args: sign_args(identity, platform, item, None, false),
            });
        }
        steps.push(Step::Run {
            program: "codesign",
            args: sign_args(identity, platform, bundle, entitlements_file, true),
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
            .map_or_else(|| "bundle".into(), |stem| stem.to_string_lossy());
        format!("{stem}.entitlements")
    }

    /// Sign the staged `bundle`: check the profile again against what the
    /// bundle claims, write the entitlements into `scratch`, copy the profile
    /// in, and run `codesign` through `run`, which returns a failing tool's
    /// output as its error.
    ///
    /// # Errors
    ///
    /// The profile no longer allows the bundle; the entitlements or the
    /// profile cannot be written; a tool fails.
    pub(crate) fn sign(
        &self,
        bundle: &Path,
        bundle_identifier: &str,
        declarations: &Declarations,
        scratch: &Path,
        run: &mut Runner<'_>,
    ) -> BuildResult<()> {
        if let Signature::Certificate {
            profile: Some(profile),
            ..
        } = &self.signature
            && profile.decoded.is_none()
        {
            return Err(Error::NeedsMacos.into());
        }
        self.check_profile(bundle_identifier, declarations, SystemTime::now())?;
        let entitlements_file = match self.entitlements(bundle_identifier, declarations) {
            Some(entitlements) => {
                let file = scratch.join(Self::entitlements_file_name(bundle));
                std::fs::write(&file, entitlements.to_plist())?;
                Some(file)
            }
            None => None,
        };
        let nested = nested_code(bundle, self.platform.apple())?;
        for step in self.steps(bundle, entitlements_file.as_deref(), &nested) {
            match step {
                Step::CopyProfile { from, to } => {
                    std::fs::copy(&from, &to)?;
                }
                Step::Run { program, args } => {
                    run(program, &args)?;
                }
            }
        }
        Ok(())
    }

    /// What `--dry-run` shows of signing the bundle at `bundle`.
    #[must_use]
    pub(crate) fn describe(
        &self,
        bundle: &Path,
        bundle_identifier: &str,
        declarations: &Declarations,
    ) -> Description {
        let entitlements = self.entitlements(bundle_identifier, declarations);
        let entitlements_file = entitlements
            .as_ref()
            .map(|_| Self::entitlements_file_name(bundle));
        let mut before_compile = Vec::new();
        let mut notes = Vec::new();
        if let Signature::Certificate {
            profile: Some(profile),
            ..
        } = &self.signature
        {
            before_compile.push(shell_line(
                "security",
                &decode_profile_args(&profile.source),
            ));
            if profile.decoded.is_none() {
                notes.push(
                    "The profile is decoded and checked only on macOS: the entitlements show \
                     the team as the App ID prefix and leave out the profile's get-task-allow"
                        .to_owned(),
                );
            }
        }
        if self.platform == BundlePlatform::IosSimulator {
            notes.push(
                "A Simulator bundle is signed ad hoc, without the device's entitlements".to_owned(),
            );
        }
        notes.extend(self.remark(declarations));
        let after_staging = self
            .steps(bundle, entitlements_file.as_deref().map(Path::new), &[])
            .iter()
            .map(Step::shell_line)
            .collect();
        Description {
            signing: self.signing(),
            bundle: bundle.to_path_buf(),
            entitlements_file,
            entitlements: entitlements.as_ref().map(Entitlements::to_plist),
            before_compile,
            after_staging,
            notes,
        }
    }
}

impl Description {
    /// The description as the lines `flui build --dry-run` prints.
    #[must_use]
    pub(crate) fn to_text(&self) -> String {
        let mut text = format!(
            "Bundle: {}\nSigning: {}\n",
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
        list("Before the build compiles", &self.before_compile);
        list("Once the bundle is staged", &self.after_staging);
        list("Notes", &self.notes);
        if let (Some(file), Some(plist)) = (&self.entitlements_file, &self.entitlements) {
            text.push_str(file);
            text.push_str(":\n");
            text.push_str(plist);
        }
        text
    }
}

/// A plan with the bundle it signs and the declarations its entitlements
/// come from.
pub(crate) struct Planned {
    pub(crate) plan: Plan,
    pub(crate) bundle: AppBundle,
    pub(crate) declarations: Declarations,
    /// Whether this host has `codesign` and `security`, which run the plan.
    pub(crate) host_signs: bool,
}

impl Planned {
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
}

/// The plan of the bundle `ctx` builds for `triple` on `platform`, as
/// `settings` (the project's `[signing.apple]`) asks, read before anything
/// compiles: the member cargo selects, what the crates it links declare, and
/// on macOS the profile decoded and checked.
///
/// # Errors
///
/// The member cannot be selected or its declarations read; an [`Error`] of
/// [`Plan::resolve`].
pub(crate) async fn plan_bundle(
    ctx: &BuilderContext,
    platform: BundlePlatform,
    triple: &str,
    settings: Option<&Settings>,
    mode: Mode,
) -> BuildResult<Planned> {
    let selected = cargo::select_target(&ctx.workspace_root, &ctx.target).await?;
    let package = selected.built_package();
    let declarations = Declarations::collect(
        Build::at(&ctx.workspace_root).selecting(Selection::of_built(Some(&package))),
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
        decode: &decode_profile,
        profile_bytes: &|path: &Path| {
            std::fs::metadata(path)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|metadata| metadata.len())
        },
        now: SystemTime::now(),
    })?;
    Ok(Planned {
        plan,
        bundle,
        declarations,
        host_signs,
    })
}

/// The property list `security cms -D` decodes from the profile at `path`,
/// or the tool's own output when it fails.
fn decode_profile(path: &Path) -> Result<Vec<u8>, String> {
    run_tool("security", &decode_profile_args(path)).map_err(|error| error.to_string())
}

/// Run `program` with `args` under a deadline: its standard output, or
/// [`BuildError::CommandFailed`] with what it wrote, verbatim.
///
/// # Errors
///
/// The tool cannot start, exceeds its deadline or fails.
pub(crate) fn run_tool(program: &str, args: &[OsString]) -> BuildResult<Vec<u8>> {
    let output = crate::proc::output_with_timeout(
        std::process::Command::new(program).args(args),
        TOOL_TIMEOUT,
    )
    .map_err(|error| BuildError::Other(format!("failed to run {program}: {error}")))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let mut written = String::from_utf8_lossy(&output.stderr).into_owned();
    written.push_str(&String::from_utf8_lossy(&output.stdout));
    Err(BuildError::CommandFailed {
        command: shell_line(program, args),
        exit_code: output.status.code().unwrap_or(-1),
        stderr: written,
    })
}

#[cfg(test)]
mod tests;
