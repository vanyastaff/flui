//! `flui doctor --domains`: whether each associated domain the application
//! declares (ADR-0307 §4) serves the file that lets its `https` links open
//! the application.
//!
//! The files live with the domain's owner, so the CLI never writes them;
//! the check fetches them, which is why it runs only when asked. An Apple
//! platform reads `https://<domain>/.well-known/apple-app-site-association`
//! for the domains of the application's Apple targets, Android reads
//! `https://<domain>/.well-known/assetlinks.json` for those of its Android
//! targets. Neither follows a redirect, so neither does the check. The
//! fetch is [`Https`], behind [`Fetch`] so the tests answer without a
//! network.
//!
//! Check ids, one per domain and file, the file's address in the event's
//! `url`: `project.apple-app-site-association` and `project.assetlinks`;
//! `project.domains` when the domains cannot be read, or, as a warning, when
//! no one binary is selectable and every member's domains are read.

use std::path::Path;
use std::time::Duration;

use super::{Check, Fix, Status};
use crate::build::apple_signing::{ProfilePrefix, Settings, TeamId};
use crate::build::error::{BuildError, BuildResult};
use crate::build::platform::BuiltPackage;
use crate::build::toolchain::cargo;
use crate::commands::build::UnitSelection;
use crate::config::FluiConfig;
use crate::declarations::verify::ManifestKind;
use crate::declarations::{Build, Declarations, Selection};

const SECTION: &str = "project";

/// The largest file read: Apple's limit for `apple-app-site-association`,
/// and more than an `assetlinks.json` of a few hundred statements needs.
const MAX_BODY: u64 = 128 * 1024;

/// How many of the names a file gives a failing check lists.
const LISTED: usize = 5;

/// The budget of one fetch, connection included.
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

/// The relation an `assetlinks.json` statement grants for verified links.
const HANDLE_ALL_URLS: &str = "delegate_permission/common.handle_all_urls";

/// The note on a passing `assetlinks.json`.
const FINGERPRINTS_NOT_COMPARED: &str = "the fingerprints are not compared with the certificate \
                                         the release is signed with";

/// The note on a passing `apple-app-site-association` of a project whose
/// `flui.toml` names no `[signing.apple] team` to compare it with.
const TEAM_NOT_COMPARED: &str = "the team identifier is not compared with the one the release is \
                                 signed by: flui.toml's [signing.apple] names no team";

/// The note on an `apple-app-site-association` compared with
/// `[signing.apple] team`, passing or failing: the App ID prefix is the
/// profile's, which this host could not read.
const PREFIX_TAKEN_AS_TEAM: &str = "the App ID prefix is taken to be [signing.apple] team: the \
                                    provisioning profile that states it is read only on a Mac, \
                                    from the ios_profile or macos_profile flui.toml names, and a \
                                    profile `flui build --dry-run` refuses is not read; `flui \
                                    build` names the profile's prefix when it is another";

/// The note on an `apple-app-site-association` compared with the App ID
/// prefix of the profile `[signing.apple]` names.
const PREFIX_OF_PROFILE: &str = "the App ID prefix is read from the provisioning profile, as \
                                 `flui build` reads it";

/// The App ID prefix an `apple-app-site-association` entry must name the
/// application under.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AppIdPrefix<'a> {
    /// The prefix of the profile `[signing.apple]` names, as `flui build`
    /// reads it.
    Profile(ProfilePrefix),
    /// `[signing.apple] team`, taken to be the prefix where the profile
    /// cannot be read.
    Team(&'a TeamId),
}

impl AppIdPrefix<'_> {
    fn as_str(&self) -> &str {
        match self {
            Self::Profile(profile) => &profile.prefix,
            Self::Team(team) => team.as_str(),
        }
    }

    /// Where the prefix comes from, after the entry that names it.
    fn source(&self) -> String {
        match self {
            Self::Profile(profile) => format!(
                "the App ID prefix of the profile flui.toml's [signing.apple] {} names",
                profile.key
            ),
            Self::Team(_) => "the team flui.toml's [signing.apple] names".to_owned(),
        }
    }

    /// Why an entry under another prefix does not open the application.
    fn signed_under(&self) -> String {
        match self {
            Self::Profile(profile) => format!(
                "the profile flui.toml's [signing.apple] {} names signs the application under \
                 App ID prefix {}",
                profile.key, profile.prefix
            ),
            Self::Team(team) => {
                format!("flui.toml's [signing.apple] signs the application by team {team}")
            }
        }
    }

    /// The note each check against this prefix carries.
    fn note(&self) -> &'static str {
        match self {
            Self::Profile(_) => PREFIX_OF_PROFILE,
            Self::Team(_) => PREFIX_TAKEN_AS_TEAM,
        }
    }
}

/// The App ID prefix `flui build` signs a bundle under, as
/// [`crate::build::apple_signing::profile_app_id_prefix`] reads it from the
/// project's profile: the
/// settings, the project's directory, the bundle identifier and the
/// declarations of the Apple targets. A test states it.
pub(super) type PrefixOfProfile<'a> =
    dyn Fn(&Settings, &Path, &str, &Declarations) -> Option<ProfilePrefix> + 'a;

/// An HTTP answer, as the check reads it.
#[derive(Debug)]
pub(super) struct Answer {
    /// The status code.
    pub(super) status: u16,
    /// The `Content-Type`, empty when the server sent none.
    pub(super) content_type: String,
    /// At most [`MAX_BODY`] bytes of the body.
    pub(super) body: Vec<u8>,
}

/// Fetches a URL without following a redirect, or says why it could not.
pub(super) trait Fetch {
    fn fetch(&self, url: &str) -> Result<Answer, String>;
}

/// The checks of each associated domain of the member `unit` selects in
/// the project at `dir`, fetched with `fetch`; an Apple file is compared
/// with the App ID prefix `prefix_of` reads from the profile, or with
/// `[signing.apple] team` when it reads none.
pub(super) fn domain_checks(
    dir: &Path,
    fetch: &dyn Fetch,
    unit: &UnitSelection,
    prefix_of: &PrefixOfProfile<'_>,
) -> Vec<Check> {
    const ID: &str = "project.domains";
    const TITLE: &str = "Associated domains";
    let failing = |detail: String| {
        vec![Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Error,
            detail,
            None,
        )]
    };
    let config = match FluiConfig::load_from(&dir.join("flui.toml")) {
        Ok(config) => config,
        Err(error) => return failing(error.to_string()),
    };
    let domains = match application_domains(dir, unit) {
        Ok(domains) => domains,
        Err(error) => return failing(error.to_string()),
    };
    let mut checks = Vec::new();
    if let Some(reason) = &domains.every_member {
        checks.push(Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Warn,
            format!(
                "no one binary is selectable ({reason}): the domains of every workspace member \
                 are checked, joined"
            ),
            Some(Fix::manual(
                "name the application with --package <member> or --example <name>, as `flui \
                 build` takes it",
            )),
        ));
    }
    if domains.apple.is_empty() && domains.android.is_empty() {
        checks.push(Check::ok(
            ID,
            SECTION,
            TITLE,
            "the application declares no associated domain".to_owned(),
        ));
        return checks;
    }
    let bundle = config.app.id.apple_bundle_id();
    let package = config.app.id.android_package();
    // Read only for an Apple file: on a Mac it decodes the profile.
    let settings = config
        .signing
        .apple
        .as_ref()
        .filter(|_| !domains.apple.is_empty());
    let prefix = settings.and_then(|settings| {
        prefix_of(
            settings,
            dir,
            &bundle,
            domains
                .apple_declarations
                .as_ref()
                .unwrap_or(&Declarations::default()),
        )
        .map(AppIdPrefix::Profile)
        .or_else(|| settings.team.as_ref().map(AppIdPrefix::Team))
    });
    let apple_checks = domains.apple.iter().map(|domain| {
        let url = format!("https://{domain}/.well-known/apple-app-site-association");
        let verdict = fetch
            .fetch(&url)
            .and_then(|answer| apple_association(&answer, &bundle, prefix.as_ref()));
        let (passing_note, failing_note) = match &prefix {
            Some(prefix) => (prefix.note(), Some(prefix.note())),
            None => (TEAM_NOT_COMPARED, None),
        };
        domain_check(
            "project.apple-app-site-association",
            "Apple app site association",
            url,
            verdict,
            Some(passing_note),
            failing_note,
        )
    });
    let android_checks = domains.android.iter().map(|domain| {
        let url = format!("https://{domain}/.well-known/assetlinks.json");
        let verdict = fetch
            .fetch(&url)
            .and_then(|answer| asset_links(&answer, package));
        domain_check(
            "project.assetlinks",
            "Android asset links",
            url,
            verdict,
            Some(FINGERPRINTS_NOT_COMPARED),
            None,
        )
    });
    checks.extend(apple_checks.chain(android_checks));
    checks
}

/// The associated domains `--domains` checks.
struct ApplicationDomains {
    /// Those of the application's Apple targets.
    apple: Vec<String>,
    /// Those of its Android targets.
    android: Vec<String>,
    /// What the Apple targets of the one binary selected declare, which its
    /// signature's entitlements read; `None` when every member is read.
    apple_declarations: Option<Declarations>,
    /// Why no one binary is selectable, when every member's domains are
    /// read instead.
    every_member: Option<String>,
}

/// The associated domains of the application `flui build` compiles in
/// `dir` when `unit` selects it, for its Apple targets and for its Android
/// ones: those the crates of the member the build selects declare, as the
/// build reads them (`Build::of_built`), so a workspace member's
/// domains are the ones a build of it signs. When `unit` names nothing and
/// no one binary is selectable (a workspace of several applications), the
/// domains of every workspace member, joined.
///
/// # Errors
///
/// The binary `unit` names cannot be selected, or the declarations cannot
/// be read.
fn application_domains(dir: &Path, unit: &UnitSelection) -> BuildResult<ApplicationDomains> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let selected = match runtime.block_on(cargo::select_target(dir, &unit.binary())) {
        Ok(selected) => selected,
        Err(error) if !unit.is_named() => return every_member_domains(dir, &error.to_string()),
        Err(error) => return Err(error),
    };
    let package = selected.built_package();
    // The Android build compiles the library, which the features the binary requires are not on for.
    let library = BuiltPackage {
        required_features: Vec::new(),
        ..package.clone()
    };
    let declarations = |package: &BuiltPackage, kind: ManifestKind| {
        Declarations::collect(Build::at(dir).of_built(Some(package)), kind.targets())
    };
    let apple = declarations(&package, ManifestKind::AppleInfo)?;
    let android = declarations(&library, ManifestKind::Android)?;
    Ok(ApplicationDomains {
        apple: domain_names(&apple),
        android: domain_names(&android),
        apple_declarations: Some(apple),
        every_member: None,
    })
}

/// The domains every member of the workspace at `dir` declares, each
/// member read as the build of it reads it, for when no one binary is
/// selectable for the reason `reason`.
///
/// # Errors
///
/// `cargo metadata` fails, or a member's declarations cannot be read.
fn every_member_domains(dir: &Path, reason: &str) -> BuildResult<ApplicationDomains> {
    let metadata = cargo_metadata::MetadataCommand::new()
        .current_dir(dir)
        .no_deps()
        .exec()
        .map_err(|error| BuildError::Other(format!("cargo metadata: {error}")))?;
    let mut apple = std::collections::BTreeSet::new();
    let mut android = std::collections::BTreeSet::new();
    for member in metadata.workspace_packages() {
        for (kind, found) in [
            (ManifestKind::AppleInfo, &mut apple),
            (ManifestKind::Android, &mut android),
        ] {
            let declarations = Declarations::collect(
                Build::at(dir).selecting(Selection::Package(&member.name)),
                kind.targets(),
            )?;
            found.extend(domain_names(&declarations));
        }
    }
    Ok(ApplicationDomains {
        apple: apple.into_iter().collect(),
        android: android.into_iter().collect(),
        apple_declarations: None,
        every_member: Some(reason.to_owned()),
    })
}

/// The associated domains `declarations` declares, as text.
fn domain_names(declarations: &Declarations) -> Vec<String> {
    declarations
        .associated_domains()
        .map(|(domain, _)| domain.to_string())
        .collect()
}

/// One domain's check: `verdict` is what passing found, or what failed,
/// each with its note.
fn domain_check(
    id: &'static str,
    title: &'static str,
    url: String,
    verdict: Result<String, String>,
    passing_note: Option<&'static str>,
    failing_note: Option<&'static str>,
) -> Check {
    let (check, note) = match verdict {
        Ok(detail) => (Check::ok(id, SECTION, title, detail), passing_note),
        Err(detail) => (
            Check::failing(
                id,
                SECTION,
                title,
                Status::Error,
                detail,
                Some(Fix::manual(format!(
                    "serve the file at {url} with status 200, without a redirect"
                ))),
            ),
            failing_note,
        ),
    };
    match note {
        Some(note) => check.with_note(note),
        None => check,
    }
    .with_url(url)
}
/// The body of `answer` when it is a file served as the platforms take it:
/// status 200, not a redirect, and of type `application/json` when
/// `json_type` asks for it.
fn served(answer: &Answer, json_type: bool) -> Result<&[u8], String> {
    match answer.status {
        200 => {}
        300..=399 => {
            return Err(format!(
                "answers with a redirect (HTTP {}), which the platform does not follow",
                answer.status
            ));
        }
        status => return Err(format!("answers HTTP {status}")),
    }
    let media_type = answer
        .content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    if json_type && !media_type.eq_ignore_ascii_case("application/json") {
        return Err(format!(
            "is served as `{}`, not `application/json`",
            if media_type.is_empty() {
                "no type"
            } else {
                media_type
            }
        ));
    }
    Ok(&answer.body)
}

/// What an `apple-app-site-association` grants `bundle`: an `applinks`
/// entry naming `<prefix>.<bundle>` with the components or paths it opens;
/// when `prefix` is known (the profile's, or `[signing.apple] team`), under
/// that prefix.
fn apple_association(
    answer: &Answer,
    bundle: &str,
    prefix: Option<&AppIdPrefix<'_>>,
) -> Result<String, String> {
    let body = served(answer, false)?;
    let file: serde_json::Value =
        serde_json::from_slice(body).map_err(|error| format!("is not JSON: {error}"))?;
    let details = file
        .get("applinks")
        .and_then(|applinks| applinks.get("details"))
        .and_then(serde_json::Value::as_array)
        .ok_or("has no `applinks.details` array")?;
    let mut named = Vec::new();
    let mut other_prefixes = Vec::new();
    for detail in details {
        // `appIDs`, or the single `appID` of the format before iOS 13.
        let ids: Vec<&str> = match detail.get("appIDs") {
            Some(ids) => strings(Some(ids)),
            None => detail
                .get("appID")
                .and_then(serde_json::Value::as_str)
                .into_iter()
                .collect(),
        };
        let under_prefix = |id: &&str| {
            prefix.is_none_or(|prefix| {
                id.split_once('.')
                    .is_some_and(|(head, _)| head == prefix.as_str())
            })
        };
        let Some(id) = ids
            .iter()
            .copied()
            .find(|id| names_bundle(id, bundle) && under_prefix(id))
        else {
            other_prefixes.extend(ids.iter().copied().filter(|id| names_bundle(id, bundle)));
            named.extend(ids);
            continue;
        };
        let opens = |key: &str| {
            detail
                .get(key)
                .and_then(serde_json::Value::as_array)
                .is_some_and(|entries| !entries.is_empty())
        };
        if !opens("components") && !opens("paths") {
            return Err(format!(
                "names {id} with no `components` or `paths`, so no link opens the application"
            ));
        }
        return Ok(match prefix {
            Some(prefix) => format!(
                "opens the application's links for {id}, {}",
                prefix.source()
            ),
            None => format!("opens the application's links for {id}"),
        });
    }
    // The App ID wanted: under the known prefix, or any team.
    let wanted = prefix.map_or_else(
        || format!("<team>.{bundle}"),
        |prefix| format!("{}.{bundle}", prefix.as_str()),
    );
    Err(match prefix {
        Some(prefix) if !other_prefixes.is_empty() => format!(
            "names {}, but not `{wanted}`: {}, so these links do not open it",
            listed(&other_prefixes),
            prefix.signed_under()
        ),
        _ if named.is_empty() => {
            format!("names no application; it needs `{wanted}` in an `appIDs` entry")
        }
        _ => format!("does not name `{wanted}`; it names {}", listed(&named)),
    })
}

/// Whether the application identifier `id` is `bundle` under a team
/// identifier: ten ASCII capitals and digits, a dot, the bundle identifier.
fn names_bundle(id: &str, bundle: &str) -> bool {
    id.split_once('.')
        .is_some_and(|(team, rest)| TeamId::is_team_id(team) && rest == bundle)
}

/// What an `assetlinks.json` grants `package`: a statement letting the
/// Android application `package` handle all URLs, with the fingerprints of
/// the certificates it is signed with.
fn asset_links(answer: &Answer, package: &str) -> Result<String, String> {
    let body = served(answer, true)?;
    let file: serde_json::Value =
        serde_json::from_slice(body).map_err(|error| format!("is not JSON: {error}"))?;
    let statements = file.as_array().ok_or("is not a JSON array of statements")?;
    let mut packages = Vec::new();
    for statement in statements {
        let grants = statement
            .get("relation")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|relations| {
                relations
                    .iter()
                    .any(|relation| relation.as_str() == Some(HANDLE_ALL_URLS))
            });
        let Some(target) = statement.get("target") else {
            continue;
        };
        if !grants
            || target.get("namespace").and_then(serde_json::Value::as_str) != Some("android_app")
        {
            continue;
        }
        let Some(name) = target
            .get("package_name")
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        if name != package {
            packages.push(name);
            continue;
        }
        let fingerprints = strings(target.get("sha256_cert_fingerprints"));
        if fingerprints.is_empty() {
            return Err(format!(
                "grants {package} with no `sha256_cert_fingerprints`, so Android verifies no \
                 build of it"
            ));
        }
        if let Some(malformed) = fingerprints
            .iter()
            .find(|fingerprint| !is_sha256_fingerprint(fingerprint))
        {
            return Err(format!(
                "grants {package} a fingerprint `{}` that is not 32 colon-separated hex \
                 bytes",
                malformed.escape_debug()
            ));
        }
        return Ok(format!(
            "lets {package} handle its links, signed by {} certificate(s)",
            fingerprints.len()
        ));
    }
    Err(if packages.is_empty() {
        format!(
            "has no `{HANDLE_ALL_URLS}` statement for an Android application; it needs one for {package}"
        )
    } else {
        format!(
            "does not grant {package} `{HANDLE_ALL_URLS}`; it grants {}",
            listed(&packages)
        )
    })
}

/// At most the first [`LISTED`] of `names` a server sent, each escaped so a
/// control character reaches the terminal as text.
fn listed(names: &[&str]) -> String {
    let mut shown: Vec<String> = names
        .iter()
        .take(LISTED)
        .map(|name| name.escape_debug().to_string())
        .collect();
    if names.len() > LISTED {
        shown.push(format!("and {} more", names.len() - LISTED));
    }
    shown.join(", ")
}

/// The strings of the JSON array `value`, none when it is not one.
fn strings(value: Option<&serde_json::Value>) -> Vec<&str> {
    value
        .and_then(serde_json::Value::as_array)
        .map_or_default(|values| {
            values
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect()
        })
}

/// Whether `fingerprint` is a SHA-256 certificate fingerprint as
/// `keytool` prints it: 32 hex bytes joined by colons.
fn is_sha256_fingerprint(fingerprint: &str) -> bool {
    let bytes: Vec<&str> = fingerprint.split(':').collect();
    bytes.len() == 32
        && bytes
            .iter()
            .all(|byte| byte.len() == 2 && byte.bytes().all(|digit| digit.is_ascii_hexdigit()))
}

/// The HTTP client the check fetches with: `ureq` over rustls, the system's
/// trust store deciding through the platform verifier, as the built-in
/// HTTP capability of a Linux host does (ADR-0280). Only `https`, no
/// redirect, a deadline over the whole exchange.
pub(super) struct Https {
    agent: ureq::Agent,
}

impl Https {
    pub(super) fn new() -> Self {
        Self {
            agent: crate::https::agent(FETCH_TIMEOUT),
        }
    }
}

impl Fetch for Https {
    fn fetch(&self, url: &str) -> Result<Answer, String> {
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|error| format!("cannot be fetched: {error}"))?;
        let content_type = response
            .headers()
            .get(ureq::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|error| match error {
                ureq::Error::BodyExceedsLimit(_) => {
                    format!("is larger than {} KiB", MAX_BODY / 1024)
                }
                error => format!("cannot be read: {error}"),
            })?;
        Ok(Answer {
            status: response.status().as_u16(),
            content_type,
            body,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Answer, AppIdPrefix, Fetch, apple_association, asset_links, domain_checks};
    use crate::build::apple_signing::{ProfilePrefix, TeamId};
    use crate::commands::build::UnitSelection;

    fn answer(status: u16, content_type: &str, body: &str) -> Answer {
        Answer {
            status,
            content_type: content_type.to_owned(),
            body: body.as_bytes().to_vec(),
        }
    }

    const FINGERPRINT: &str = "14:6D:E9:83:C5:73:06:50:D8:EE:B9:95:2F:34:FC:64:16:A0:83:42:E6:1D:BE:A8:8A:04:96:B2:3F:CF:44:E5";

    /// The checks of the project at `dir`, of the binary `flui build`
    /// selects by default, on a host that reads no profile.
    fn checks_of(dir: &std::path::Path, fetch: &dyn Fetch) -> Vec<super::Check> {
        domain_checks(dir, fetch, &UnitSelection::default(), &|_, _, _, _| None)
    }

    /// Answers from a table, recording each address it is asked for; an
    /// address with no answer fails as an unresolved host does.
    struct Answers {
        answers: Vec<(&'static str, u16, &'static str, String)>,
        asked: std::cell::RefCell<Vec<String>>,
    }

    impl Fetch for Answers {
        fn fetch(&self, url: &str) -> Result<Answer, String> {
            self.asked.borrow_mut().push(url.to_owned());
            self.answers
                .iter()
                .find(|(address, ..)| *address == url)
                .map(|(_, status, content_type, body)| answer(*status, content_type, body))
                .ok_or_else(|| "cannot be fetched: dns failed".to_owned())
        }
    }

    /// Each associated domain gets the Apple and the Android file checked,
    /// the address in the check: served files pass, a redirect and a domain
    /// that cannot be fetched fail; a project declaring no domain fetches
    /// nothing.
    #[test]
    fn each_associated_domain_is_checked_for_both_files() {
        let project = |declares: &str| {
            let dir = tempfile::tempdir().expect("a temporary directory");
            std::fs::create_dir_all(dir.path().join("src")).expect("src");
            std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").expect("main.rs");
            std::fs::write(
                dir.path().join("Cargo.toml"),
                format!(
                    "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                     [workspace]\n[package.metadata.flui.declares]\nschema = 3\n{declares}"
                ),
            )
            .expect("Cargo.toml");
            std::fs::write(
                dir.path().join("flui.toml"),
                "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n",
            )
            .expect("flui.toml");
            dir
        };
        let links = format!(
            r#"[{{"relation":["delegate_permission/common.handle_all_urls"],"target":{{"namespace":"android_app","package_name":"com.example.notes","sha256_cert_fingerprints":["{FINGERPRINT}"]}}}}]"#
        );
        let answers = Answers {
            answers: vec![
                (
                    "https://notes.example.com/.well-known/apple-app-site-association",
                    200,
                    "application/json",
                    r#"{"applinks":{"details":[{"appIDs":["ABCDE12345.com.example.notes"],"components":[{"/":"/note/*"}]}]}}"#
                        .to_owned(),
                ),
                (
                    "https://notes.example.com/.well-known/assetlinks.json",
                    200,
                    "application/json",
                    links,
                ),
                (
                    "https://old.example.com/.well-known/apple-app-site-association",
                    301,
                    "text/html",
                    String::new(),
                ),
            ],
            asked: std::cell::RefCell::default(),
        };
        let dir = project("associated-domains = [\"notes.example.com\", \"old.example.com\"]\n");
        let checks: Vec<(&str, Option<String>, super::Status, String)> =
            checks_of(dir.path(), &answers)
                .into_iter()
                .map(|check| (check.id, check.url, check.status, check.detail))
                .collect();
        let at = |url: &str| Some(url.to_owned());
        assert_eq!(
            checks,
            [
                (
                    "project.apple-app-site-association",
                    at("https://notes.example.com/.well-known/apple-app-site-association"),
                    super::Status::Ok,
                    "opens the application's links for ABCDE12345.com.example.notes".to_owned(),
                ),
                (
                    "project.apple-app-site-association",
                    at("https://old.example.com/.well-known/apple-app-site-association"),
                    super::Status::Error,
                    "answers with a redirect (HTTP 301), which the platform does not follow"
                        .to_owned(),
                ),
                (
                    "project.assetlinks",
                    at("https://notes.example.com/.well-known/assetlinks.json"),
                    super::Status::Ok,
                    "lets com.example.notes handle its links, signed by 1 certificate(s)"
                        .to_owned(),
                ),
                (
                    "project.assetlinks",
                    at("https://old.example.com/.well-known/assetlinks.json"),
                    super::Status::Error,
                    "cannot be fetched: dns failed".to_owned(),
                ),
            ]
        );

        // Without `[signing.apple] team` a passing Apple check says the team
        // was not compared; the Android one, that the fingerprints were not.
        let notes: Vec<(&str, Option<&str>)> = checks_of(dir.path(), &answers)
            .into_iter()
            .filter(|check| check.status == super::Status::Ok)
            .map(|check| (check.id, check.note))
            .collect();
        assert_eq!(
            notes,
            [
                (
                    "project.apple-app-site-association",
                    Some(super::TEAM_NOT_COMPARED)
                ),
                ("project.assetlinks", Some(super::FINGERPRINTS_NOT_COMPARED)),
            ]
        );

        answers.asked.borrow_mut().clear();
        let none = project("");
        let checks = checks_of(none.path(), &answers);
        assert_eq!(
            checks.iter().map(|check| check.id).collect::<Vec<_>>(),
            ["project.domains"]
        );
        assert_eq!(
            answers.asked.borrow().len(),
            0,
            "a project without domains fetches nothing"
        );
    }

    /// An `apple-app-site-association` opens the application's links when
    /// an `applinks` entry names its bundle under a team with what it opens;
    /// a redirect, another application, a malformed team, an entry opening
    /// nothing and a file that is not JSON each fail with the reason.
    #[test]
    fn an_apple_association_names_the_application_with_what_it_opens() {
        let bundle = "com.example.notes";
        let cases: [(&str, Answer, Result<&str, &str>); 8] = [
            (
                "components",
                answer(
                    200,
                    "application/json",
                    r#"{"applinks":{"details":[{"appIDs":["ABCDE12345.com.example.notes"],"components":[{"/":"/note/*"}]}]}}"#,
                ),
                Ok("opens the application's links for ABCDE12345.com.example.notes"),
            ),
            (
                "legacy appID and paths, no content type",
                answer(
                    200,
                    "",
                    r#"{"applinks":{"apps":[],"details":[{"appID":"ABCDE12345.com.example.notes","paths":["/note/*"]}]}}"#,
                ),
                Ok("opens the application's links for ABCDE12345.com.example.notes"),
            ),
            (
                "redirect",
                answer(301, "text/html", ""),
                Err("answers with a redirect (HTTP 301), which the platform does not follow"),
            ),
            (
                "missing",
                answer(404, "text/html", "<html/>"),
                Err("answers HTTP 404"),
            ),
            (
                "another application",
                answer(
                    200,
                    "application/json",
                    r#"{"applinks":{"details":[{"appIDs":["ABCDE12345.com.example.other"],"components":[{"/":"*"}]}]}}"#,
                ),
                Err(
                    "does not name `<team>.com.example.notes`; it names ABCDE12345.com.example.other",
                ),
            ),
            (
                "no team",
                answer(
                    200,
                    "application/json",
                    r#"{"applinks":{"details":[{"appIDs":["com.example.notes"],"components":[{"/":"*"}]}]}}"#,
                ),
                Err("does not name `<team>.com.example.notes`; it names com.example.notes"),
            ),
            (
                "opens nothing",
                answer(
                    200,
                    "application/json",
                    r#"{"applinks":{"details":[{"appIDs":["ABCDE12345.com.example.notes"],"components":[]}]}}"#,
                ),
                Err(
                    "names ABCDE12345.com.example.notes with no `components` or `paths`, so no link opens the application",
                ),
            ),
            (
                "no applinks",
                answer(200, "application/json", r#"{"webcredentials":{"apps":[]}}"#),
                Err("has no `applinks.details` array"),
            ),
        ];
        let mut failures = Vec::new();
        for (name, answer, expected) in cases {
            let verdict = apple_association(&answer, bundle, None);
            if verdict.as_deref() != expected.map_err(str::to_owned).as_deref() {
                failures.push(format!("{name}: {verdict:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
        assert!(
            apple_association(&answer(200, "", "<html>"), bundle, None)
                .is_err_and(|reason| reason.starts_with("is not JSON")),
        );
        // What the server names is listed escaped, the first few of it.
        let many = r#"{"applinks":{"details":[{"appIDs":["A\u001b[2J","B","C","D","E","F","G"],"components":[{"/":"*"}]}]}}"#;
        assert_eq!(
            apple_association(&answer(200, "", many), bundle, None),
            Err(
                "does not name `<team>.com.example.notes`; it names A\\u{1b}[2J, B, C, D, E, and 2 \
                 more"
                    .to_owned()
            ),
        );
    }

    /// When `flui.toml` names the `[signing.apple] team`, an
    /// `apple-app-site-association` opens the application's links only by
    /// an `appIDs` or `appID` entry under that team; one naming the bundle
    /// under another team or under none is reported naming the team, and a
    /// passing or failing check carries the note that the App ID prefix is
    /// taken to be the team. Where the profile's prefix is read, as `flui
    /// build` reads it, the entry is compared with that prefix instead.
    #[test]
    fn an_apple_association_names_the_team_flui_toml_signs_with() {
        let bundle = "com.example.notes";
        let team = TeamId::try_new("ABCDE12345").expect("a Team ID");
        let file = |details: &str| answer(200, "application/json", details);
        let mismatch = "names ZZZZZ99999.com.example.notes, but not \
                        `ABCDE12345.com.example.notes`: flui.toml's [signing.apple] signs the \
                        application by team ABCDE12345, so these links do not open it";
        let cases: [(&str, Answer, Result<&str, &str>); 5] = [
            (
                "the bundle under no team",
                file(
                    r#"{"applinks":{"details":[{"appIDs":["com.example.notes"],"components":[{"/":"*"}]}]}}"#,
                ),
                Err("does not name `ABCDE12345.com.example.notes`; it names com.example.notes"),
            ),
            (
                "appIDs of another team",
                file(
                    r#"{"applinks":{"details":[{"appIDs":["ZZZZZ99999.com.example.notes"],"components":[{"/":"*"}]}]}}"#,
                ),
                Err(mismatch),
            ),
            (
                "appID of another team",
                file(
                    r#"{"applinks":{"details":[{"appID":"ZZZZZ99999.com.example.notes","paths":["*"]}]}}"#,
                ),
                Err(mismatch),
            ),
            (
                "appIDs of both teams",
                file(
                    r#"{"applinks":{"details":[{"appIDs":["ZZZZZ99999.com.example.notes","ABCDE12345.com.example.notes"],"components":[{"/":"*"}]}]}}"#,
                ),
                Ok(
                    "opens the application's links for ABCDE12345.com.example.notes, the team \
                     flui.toml's [signing.apple] names",
                ),
            ),
            (
                "appID of the team",
                file(
                    r#"{"applinks":{"details":[{"appID":"ABCDE12345.com.example.notes","paths":["*"]}]}}"#,
                ),
                Ok(
                    "opens the application's links for ABCDE12345.com.example.notes, the team \
                     flui.toml's [signing.apple] names",
                ),
            ),
        ];
        let mut failures = Vec::new();
        for (name, answer, expected) in cases {
            let verdict = apple_association(&answer, bundle, Some(&AppIdPrefix::Team(&team)));
            if verdict.as_deref() != expected.map_err(str::to_owned).as_deref() {
                failures.push(format!("{name}: {verdict:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");

        let dir = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir_all(dir.path().join("src")).expect("src");
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").expect("main.rs");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n\
             [package.metadata.flui.declares]\nschema = 3\n\
             associated-domains = [\"notes.example.com\"]\n",
        )
        .expect("Cargo.toml");
        std::fs::write(
            dir.path().join("flui.toml"),
            "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n\
             [signing.apple]\nteam = \"ABCDE12345\"\n",
        )
        .expect("flui.toml");
        let answers = Answers {
            answers: vec![(
                "https://notes.example.com/.well-known/apple-app-site-association",
                200,
                "application/json",
                r#"{"applinks":{"details":[{"appIDs":["ABCDE12345.com.example.notes"],"components":[{"/":"*"}]}]}}"#
                    .to_owned(),
            )],
            asked: std::cell::RefCell::default(),
        };
        let apple = checks_of(dir.path(), &answers)
            .into_iter()
            .find(|check| check.id == "project.apple-app-site-association")
            .expect("the Apple check");
        assert_eq!(apple.status, super::Status::Ok, "{}", apple.detail);
        assert_eq!(apple.note, Some(super::PREFIX_TAKEN_AS_TEAM));

        // The same entry where the profile's prefix is read: the check
        // compares it with that prefix, which the resolver is asked for
        // with the project's settings, directory, bundle and Apple
        // declarations.
        let asked = std::cell::RefCell::new(Vec::new());
        let asked = &asked;
        let profile = |prefix: &'static str| {
            move |settings: &crate::build::apple_signing::Settings,
                  project: &std::path::Path,
                  bundle: &str,
                  declarations: &crate::declarations::Declarations| {
                asked.borrow_mut().push((
                    settings.team.as_ref().map(ToString::to_string),
                    project.to_path_buf(),
                    bundle.to_owned(),
                    declarations.associated_domains().count(),
                ));
                Some(ProfilePrefix {
                    key: "ios_profile",
                    prefix: prefix.to_owned(),
                })
            }
        };
        let apple_of = |prefix_of: &super::PrefixOfProfile<'_>| {
            domain_checks(dir.path(), &answers, &UnitSelection::default(), prefix_of)
                .into_iter()
                .find(|check| check.id == "project.apple-app-site-association")
                .expect("the Apple check")
        };
        let of_team = apple_of(&profile("ABCDE12345"));
        assert_eq!(of_team.status, super::Status::Ok, "{}", of_team.detail);
        assert_eq!(
            of_team.detail,
            "opens the application's links for ABCDE12345.com.example.notes, the App ID prefix \
             of the profile flui.toml's [signing.apple] ios_profile names"
        );
        assert_eq!(of_team.note, Some(super::PREFIX_OF_PROFILE));
        let other = apple_of(&profile("PREFIX6789"));
        assert_eq!(other.status, super::Status::Error);
        assert_eq!(
            other.detail,
            "names ABCDE12345.com.example.notes, but not `PREFIX6789.com.example.notes`: the \
             profile flui.toml's [signing.apple] ios_profile names signs the application under \
             App ID prefix PREFIX6789, so these links do not open it"
        );
        assert_eq!(other.note, Some(super::PREFIX_OF_PROFILE));
        assert_eq!(
            asked.borrow()[0],
            (
                Some("ABCDE12345".to_owned()),
                dir.path().to_path_buf(),
                "com.example.notes".to_owned(),
                1
            )
        );

        // Compared with the team, a failing check carries the note that the
        // prefix was taken to be the team as well.
        let team_answers = Answers {
            answers: vec![(
                "https://notes.example.com/.well-known/apple-app-site-association",
                200,
                "application/json",
                r#"{"applinks":{"details":[{"appIDs":["PREFIX6789.com.example.notes"],"components":[{"/":"*"}]}]}}"#
                    .to_owned(),
            )],
            asked: std::cell::RefCell::default(),
        };
        let failing = checks_of(dir.path(), &team_answers)
            .into_iter()
            .find(|check| check.id == "project.apple-app-site-association")
            .expect("the Apple check");
        assert_eq!(failing.status, super::Status::Error);
        assert!(
            failing
                .detail
                .contains("signs the application by team ABCDE12345"),
            "{}",
            failing.detail
        );
        assert_eq!(failing.note, Some(super::PREFIX_TAKEN_AS_TEAM));
    }

    /// An `assetlinks.json` lets the application handle its links when a
    /// `handle_all_urls` statement names its package with well-formed
    /// fingerprints, served as `application/json`; another package, another
    /// relation, no or a malformed fingerprint and another type each fail.
    #[test]
    fn asset_links_grant_the_package_with_its_fingerprints() {
        let package = "com.example.notes";
        let statement = |relation: &str, name: &str, fingerprints: &str| {
            format!(
                r#"[{{"relation":["{relation}"],"target":{{"namespace":"android_app","package_name":"{name}","sha256_cert_fingerprints":[{fingerprints}]}}}}]"#
            )
        };
        let all = "delegate_permission/common.handle_all_urls";
        let good = statement(all, package, &format!("\"{FINGERPRINT}\""));
        let cases: [(&str, Answer, Result<&str, &str>); 7] = [
            (
                "granted",
                answer(200, "application/json; charset=utf-8", &good),
                Ok("lets com.example.notes handle its links, signed by 1 certificate(s)"),
            ),
            (
                "another type",
                answer(200, "text/plain", &good),
                Err("is served as `text/plain`, not `application/json`"),
            ),
            (
                "redirect",
                answer(302, "", ""),
                Err("answers with a redirect (HTTP 302), which the platform does not follow"),
            ),
            (
                "another package",
                answer(
                    200,
                    "application/json",
                    &statement(all, "com.example.other", &format!("\"{FINGERPRINT}\"")),
                ),
                Err(
                    "does not grant com.example.notes `delegate_permission/common.handle_all_urls`; it grants com.example.other",
                ),
            ),
            (
                "another relation",
                answer(
                    200,
                    "application/json",
                    &statement(
                        "delegate_permission/common.get_login_creds",
                        package,
                        &format!("\"{FINGERPRINT}\""),
                    ),
                ),
                Err(
                    "has no `delegate_permission/common.handle_all_urls` statement for an Android application; it needs one for com.example.notes",
                ),
            ),
            (
                "no fingerprint",
                answer(200, "application/json", &statement(all, package, "")),
                Err(
                    "grants com.example.notes with no `sha256_cert_fingerprints`, so Android verifies no build of it",
                ),
            ),
            (
                "malformed fingerprint",
                answer(
                    200,
                    "application/json",
                    &statement(all, package, "\"14:6D\""),
                ),
                Err(
                    "grants com.example.notes a fingerprint `14:6D` that is not 32 colon-separated hex bytes",
                ),
            ),
        ];
        let mut failures = Vec::new();
        for (name, answer, expected) in cases {
            let verdict = asset_links(&answer, package);
            if verdict.as_deref() != expected.map_err(str::to_owned).as_deref() {
                failures.push(format!("{name}: {verdict:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// A domain declared under a feature the binary requires is asked of the Apple file alone: the
    /// Android build compiles the library, without that feature.
    #[test]
    fn a_domain_of_a_required_feature_is_not_asked_of_android() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let root = dir.path();
        std::fs::create_dir(root.join("src")).expect("src");
        for (file, text) in [
            (
                "Cargo.toml",
                "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n\
                 [features]\nlinks = []\n\
                 [[bin]]\nname = \"notes\"\npath = \"src/main.rs\"\nrequired-features = [\"links\"]\n\
                 [package.metadata.flui.declares]\nschema = 3\n\
                 [package.metadata.flui.declares.features.links]\n\
                 associated-domains = [\"notes.example.com\"]\n",
            ),
            ("src/lib.rs", ""),
            ("src/main.rs", "fn main() {}\n"),
            (
                "flui.toml",
                "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n",
            ),
        ] {
            std::fs::write(root.join(file), text).expect(file);
        }
        let answers = Answers {
            answers: Vec::new(),
            asked: std::cell::RefCell::default(),
        };
        let checks = checks_of(root, &answers);
        assert_eq!(
            *answers.asked.borrow(),
            ["https://notes.example.com/.well-known/apple-app-site-association"],
            "{:?}",
            checks.iter().map(|check| &check.detail).collect::<Vec<_>>()
        );
    }

    /// In a workspace the domains checked are those of the member `flui
    /// build` selects, the one application, not a sibling library's that
    /// the application does not link.
    #[test]
    fn the_domains_checked_are_those_of_the_member_the_build_selects() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let root = dir.path();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"app\", \"other\"]\nresolver = \"3\"\n",
        )
        .expect("Cargo.toml");
        for (member, source, domain) in [
            ("app", "src/main.rs", "notes.example.com"),
            ("other", "src/lib.rs", "other.example.com"),
        ] {
            std::fs::create_dir_all(root.join(member).join("src")).expect("src");
            std::fs::write(root.join(member).join(source), "fn main() {}\n").expect("source");
            std::fs::write(
                root.join(member).join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{member}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                     [package.metadata.flui.declares]\nschema = 3\n\
                     associated-domains = [\"{domain}\"]\n"
                ),
            )
            .expect("member Cargo.toml");
        }
        std::fs::write(
            root.join("flui.toml"),
            "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n",
        )
        .expect("flui.toml");
        let answers = Answers {
            answers: Vec::new(),
            asked: std::cell::RefCell::default(),
        };
        let checks = checks_of(root, &answers);
        assert!(
            checks.iter().all(|check| check.id != "project.domains"),
            "{:?}",
            checks.iter().map(|check| &check.detail).collect::<Vec<_>>()
        );
        assert_eq!(
            *answers.asked.borrow(),
            [
                "https://notes.example.com/.well-known/apple-app-site-association",
                "https://notes.example.com/.well-known/assetlinks.json",
            ]
        );
    }

    /// In a workspace of two applications `--package` names the member
    /// whose domains are checked, as `flui build --package` selects it;
    /// without it no one binary is selectable, so every member's domains
    /// are checked, joined, with a warning that names the options.
    #[test]
    fn a_workspace_of_applications_is_checked_by_the_member_named_or_every_member() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let root = dir.path();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"notes\", \"mail\"]\nresolver = \"3\"\n",
        )
        .expect("Cargo.toml");
        for (member, domain) in [("notes", "notes.example.com"), ("mail", "mail.example.com")] {
            std::fs::create_dir_all(root.join(member).join("src")).expect("src");
            std::fs::write(root.join(member).join("src/main.rs"), "fn main() {}\n")
                .expect("main.rs");
            std::fs::write(
                root.join(member).join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{member}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                     [package.metadata.flui.declares]\nschema = 3\n\
                     associated-domains = [\"{domain}\"]\n"
                ),
            )
            .expect("member Cargo.toml");
        }
        std::fs::write(
            root.join("flui.toml"),
            "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n",
        )
        .expect("flui.toml");
        let apple_urls = |unit: &UnitSelection| {
            let answers = Answers {
                answers: Vec::new(),
                asked: std::cell::RefCell::default(),
            };
            let checks = domain_checks(root, &answers, unit, &|_, _, _, _| None);
            let warnings: Vec<String> = checks
                .iter()
                .filter(|check| check.id == "project.domains")
                .map(|check| format!("{:?}: {}", check.status, check.detail))
                .collect();
            let asked: Vec<String> = answers
                .asked
                .borrow()
                .iter()
                .filter(|url| url.ends_with("apple-app-site-association"))
                .cloned()
                .collect();
            (warnings, asked)
        };

        let (warnings, asked) = apple_urls(&UnitSelection {
            example: None,
            package: Some("mail".to_owned()),
        });
        assert_eq!(warnings, Vec::<String>::new());
        assert_eq!(
            asked,
            ["https://mail.example.com/.well-known/apple-app-site-association"]
        );

        let (warnings, asked) = apple_urls(&UnitSelection::default());
        assert!(
            warnings.len() == 1
                && warnings[0].starts_with("Warn: no one binary is selectable (")
                && warnings[0]
                    .ends_with("): the domains of every workspace member are checked, joined"),
            "{warnings:?}"
        );
        assert_eq!(
            asked,
            [
                "https://mail.example.com/.well-known/apple-app-site-association",
                "https://notes.example.com/.well-known/apple-app-site-association",
            ]
        );

        let (warnings, _) = apple_urls(&UnitSelection {
            example: None,
            package: Some("absent".to_owned()),
        });
        assert!(
            warnings.len() == 1 && warnings[0].starts_with("Error: "),
            "a member named and absent is refused, not read as every member: {warnings:?}"
        );
    }
}
