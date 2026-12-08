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
//! `project.domains` when the domains cannot be read.

use std::path::Path;
use std::time::Duration;

use super::{Check, Fix, Status};
use crate::build::apple_signing::TeamId;
use crate::build::error::BuildResult;
use crate::build::platform::BuildUnit;
use crate::build::util::cargo;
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

/// The note on a passing `apple-app-site-association` compared with
/// `[signing.apple] team`: the App ID prefix is the profile's, which the
/// check does not decode.
const PREFIX_TAKEN_AS_TEAM: &str = "the App ID prefix is taken to be [signing.apple] team, not \
                                    read from the provisioning profile; `flui build` names the \
                                    profile's prefix when it is another";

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

/// The checks of each associated domain the project at `dir` declares,
/// fetched with `fetch`.
pub(super) fn domain_checks(dir: &Path, fetch: &dyn Fetch) -> Vec<Check> {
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
    let (apple, android) = match application_domains(dir) {
        Ok(domains) => domains,
        Err(error) => return failing(error.to_string()),
    };
    if apple.is_empty() && android.is_empty() {
        return vec![Check::ok(
            ID,
            SECTION,
            TITLE,
            "the application declares no associated domain".to_owned(),
        )];
    }
    let bundle = config.app.id.apple_bundle_id();
    let package = config.app.id.android_package();
    let team = config
        .signing
        .apple
        .as_ref()
        .and_then(|apple| apple.team.as_ref());
    let apple_checks = apple.iter().map(|domain| {
        let url = format!("https://{domain}/.well-known/apple-app-site-association");
        let verdict = fetch
            .fetch(&url)
            .and_then(|answer| apple_association(&answer, &bundle, team));
        domain_check(
            "project.apple-app-site-association",
            "Apple app site association",
            url,
            verdict,
            Some(if team.is_some() {
                PREFIX_TAKEN_AS_TEAM
            } else {
                TEAM_NOT_COMPARED
            }),
        )
    });
    let android_checks = android.iter().map(|domain| {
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
        )
    });
    apple_checks.chain(android_checks).collect()
}

/// The associated domains of the application `flui build` compiles in
/// `dir`, for its Apple targets and for its Android ones: those the crates
/// of the member the build selects declare, as the build reads them
/// (`Selection::of_built`), so a workspace member's domains are the ones a
/// build of it signs.
///
/// # Errors
///
/// The build cannot select one application, or its declarations cannot be
/// read.
fn application_domains(dir: &Path) -> BuildResult<(Vec<String>, Vec<String>)> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let selected = runtime.block_on(cargo::select_target(dir, &BuildUnit::DefaultBinary))?;
    let package = selected.built_package();
    let domains = |kind: ManifestKind| -> BuildResult<Vec<String>> {
        let declarations = Declarations::collect(
            Build::at(dir).selecting(Selection::of_built(Some(&package))),
            kind.targets(),
        )?;
        Ok(declarations
            .associated_domains()
            .map(|(domain, _)| domain.to_string())
            .collect())
    };
    Ok((
        domains(ManifestKind::AppleInfo)?,
        domains(ManifestKind::Android)?,
    ))
}

/// One domain's check: `verdict` is what passing found, or what failed.
fn domain_check(
    id: &'static str,
    title: &'static str,
    url: String,
    verdict: Result<String, String>,
    passing_note: Option<&'static str>,
) -> Check {
    match verdict {
        Ok(detail) => {
            let passing = Check::ok(id, SECTION, title, detail);
            match passing_note {
                Some(note) => passing.with_note(note),
                None => passing,
            }
            .with_url(url)
        }
        Err(detail) => Check::failing(
            id,
            SECTION,
            title,
            Status::Error,
            detail,
            Some(Fix::manual(format!(
                "serve the file at {url} with status 200, without a redirect"
            ))),
        )
        .with_url(url),
    }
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
/// entry naming `<team>.<bundle>` with the components or paths it opens;
/// when `flui.toml` names the `team` the bundle is signed by, under that
/// team.
fn apple_association(
    answer: &Answer,
    bundle: &str,
    team: Option<&TeamId>,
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
    let mut other_teams = Vec::new();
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
        let of_team = |id: &&str| {
            team.is_none_or(|team| {
                id.split_once('.')
                    .is_some_and(|(prefix, _)| prefix == team.as_str())
            })
        };
        let Some(id) = ids
            .iter()
            .copied()
            .find(|id| names_bundle(id, bundle) && of_team(id))
        else {
            other_teams.extend(ids.iter().copied().filter(|id| names_bundle(id, bundle)));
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
        return Ok(match team {
            Some(_) => format!(
                "opens the application's links for {id}, the team flui.toml's [signing.apple] \
                 names"
            ),
            None => format!("opens the application's links for {id}"),
        });
    }
    // The App ID wanted: under the team flui.toml names, or any team.
    let wanted = team.map_or_else(
        || format!("<team>.{bundle}"),
        |team| format!("{team}.{bundle}"),
    );
    Err(
        if let (Some(team), false) = (team, other_teams.is_empty()) {
            format!(
                "names {}, but not `{team}.{bundle}`: flui.toml's [signing.apple] signs the \
             application by team {team}, so these links do not open it",
                listed(&other_teams)
            )
        } else if named.is_empty() {
            format!("names no application; it needs `{wanted}` in an `appIDs` entry")
        } else {
            format!("does not name `{wanted}`; it names {}", listed(&named))
        },
    )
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
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(std::sync::Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(true)
            // A redirect is answered as it is: neither platform follows one.
            .max_redirects(0)
            // A status is the check's to read, not a failure of the fetch.
            .http_status_as_error(false)
            .timeout_global(Some(FETCH_TIMEOUT))
            .build();
        Self {
            agent: config.new_agent(),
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
    use super::{Answer, Fetch, apple_association, asset_links, domain_checks};
    use crate::build::apple_signing::TeamId;

    fn answer(status: u16, content_type: &str, body: &str) -> Answer {
        Answer {
            status,
            content_type: content_type.to_owned(),
            body: body.as_bytes().to_vec(),
        }
    }

    const FINGERPRINT: &str = "14:6D:E9:83:C5:73:06:50:D8:EE:B9:95:2F:34:FC:64:16:A0:83:42:E6:1D:BE:A8:8A:04:96:B2:3F:CF:44:E5";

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
            domain_checks(dir.path(), &answers)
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
        let notes: Vec<(&str, Option<&str>)> = domain_checks(dir.path(), &answers)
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
        let checks = domain_checks(none.path(), &answers);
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
    /// passing check carries the note that the App ID prefix is taken to be
    /// the team.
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
            let verdict = apple_association(&answer, bundle, Some(&team));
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
        let apple = domain_checks(dir.path(), &answers)
            .into_iter()
            .find(|check| check.id == "project.apple-app-site-association")
            .expect("the Apple check");
        assert_eq!(apple.status, super::Status::Ok, "{}", apple.detail);
        assert_eq!(apple.note, Some(super::PREFIX_TAKEN_AS_TEAM));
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
        let checks = domain_checks(root, &answers);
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
}
