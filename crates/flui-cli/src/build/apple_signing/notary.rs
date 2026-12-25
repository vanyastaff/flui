//! Notarisation of a macOS bundle: Apple's service reads the signed bundle,
//! and the ticket it issues is stapled to the bundle, so Gatekeeper opens a
//! copy that came over the network, offline too.
//!
//! The bundle is staged and signed on a Mac, so Apple's own `notarytool` and
//! `stapler` are there; both come with Xcode. They run on the staged bundle,
//! before it is published: one the service refuses leaves the earlier output.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use super::{Identity, Plan, Signature};
use crate::app_store::{self, Settings};
use crate::build::error::{BuildError, BuildResult};
use crate::build::staging::RunTool;

/// The kind of certificate the service asks for, as its common name starts.
const DEVELOPER_ID: &str = "Developer ID Application";

/// How long `notarytool` waits for the service, as it takes it. Most bundles
/// are read in minutes; the first of an account can take an hour.
const SERVICE_WAIT: &str = "2h";

/// How long one of the tools may run: the service's wait, with the upload
/// before it.
pub(crate) const DEADLINE: Duration = Duration::from_hours(3);

/// The most problems of a refused bundle an error lists.
const LISTED: usize = 10;

/// Why a bundle cannot be handed to the service.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Error {
    /// `flui.toml` names no API key.
    #[error(
        "--notarize sends the bundle to Apple with an App Store Connect API key: add [app_store] \
         with `key`, `key_id` and `issuer` to flui.toml"
    )]
    NoKey,
    /// The bundle would not be signed with a certificate.
    #[error(
        "--notarize needs a bundle signed with a certificate: name a \"{DEVELOPER_ID}\" one as \
         [signing.apple] identity in flui.toml"
    )]
    NotSigned,
    /// The certificate is of a kind the service refuses.
    #[error(
        "flui.toml: [signing.apple] identity `{name}` cannot be notarised: Apple's service takes a \
         bundle signed with a \"{DEVELOPER_ID}\" certificate"
    )]
    OtherCertificate { name: String },
    /// The key file cannot sign for the account.
    #[error(transparent)]
    Key(#[from] app_store::Error),
}

/// The account a bundle is notarised for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notary {
    key: PathBuf,
    settings: Settings,
}

/// What `notarytool submit` prints.
#[derive(Deserialize)]
struct Submission {
    id: String,
    status: String,
}

/// What `notarytool log` prints.
#[derive(Deserialize)]
struct Log {
    /// `null` for a bundle without any.
    issues: Option<Vec<Issue>>,
}

#[derive(Deserialize)]
struct Issue {
    path: Option<String>,
    message: String,
}

impl Notary {
    /// The notary for the bundle `plan` signs, with the key `settings` of the
    /// `flui.toml` in `project_dir` names.
    ///
    /// # Errors
    ///
    /// Every reason this host knows for which the service would refuse the
    /// bundle, so none is found after the compile.
    pub(crate) fn resolve(
        plan: &Plan,
        settings: Option<&Settings>,
        project_dir: &Path,
    ) -> Result<Self, Error> {
        let settings = settings.ok_or(Error::NoKey)?;
        if plan.signing() != Signature::Signed {
            return Err(Error::NotSigned);
        }
        // A hash, and a name without its kind, are the service's to judge.
        if let Some(name) = plan.identity().map(Identity::as_str)
            && let Some((kind, _)) = name.split_once(": ")
            && kind != DEVELOPER_ID
        {
            return Err(Error::OtherCertificate {
                name: name.to_owned(),
            });
        }
        app_store::key::ApiKey::read(settings, project_dir)?;
        Ok(Self {
            key: project_dir.join(&settings.key),
            settings: settings.clone(),
        })
    }

    /// Have the service read the signed bundle at `bundle` and staple its
    /// ticket to it, writing the archive it is sent as in `scratch`.
    ///
    /// # Errors
    ///
    /// A tool fails, or the service refuses the bundle: the error lists what
    /// it found.
    pub(crate) fn notarise(
        &self,
        bundle: &Path,
        scratch: &Path,
        tool: &mut RunTool<'_>,
    ) -> BuildResult<()> {
        let archive = scratch.join("notarise.zip");
        tool(
            "ditto",
            &[
                "-c".into(),
                "-k".into(),
                "--keepParent".into(),
                bundle.into(),
                archive.clone().into(),
            ],
        )?;
        let mut submit: Vec<OsString> = vec!["notarytool".into(), "submit".into(), archive.into()];
        submit.extend(self.account());
        submit.extend(
            [
                "--wait",
                "--timeout",
                SERVICE_WAIT,
                "--output-format",
                "json",
            ]
            .map(OsString::from),
        );
        let answer = tool("xcrun", &submit)?;
        let submission: Submission = serde_json::from_slice(&answer).map_err(|error| {
            refused(&format!(
                "`notarytool submit` did not say how it ended: {error}"
            ))
        })?;
        if submission.status != "Accepted" {
            return Err(refused(&format!(
                "Apple's notary service answered {} to submission {}: {}",
                submission.status,
                submission.id,
                self.problems(&submission.id, tool)
            )));
        }
        tool("xcrun", &["stapler".into(), "staple".into(), bundle.into()])?;
        Ok(())
    }

    /// The options that name the account to `notarytool`. The key is a path,
    /// so nothing secret is on the command line.
    fn account(&self) -> Vec<OsString> {
        let mut options: Vec<OsString> = vec![
            "--key".into(),
            self.key.clone().into(),
            "--key-id".into(),
            self.settings.key_id.as_str().into(),
        ];
        if let Some(issuer) = &self.settings.issuer {
            options.extend(["--issuer".into(), issuer.as_str().into()]);
        }
        options
    }

    /// What the service found in the bundle of `submission`, or why its log
    /// cannot be read.
    fn problems(&self, submission: &str, tool: &mut RunTool<'_>) -> String {
        let mut log: Vec<OsString> = vec!["notarytool".into(), "log".into(), submission.into()];
        log.extend(self.account());
        let read = tool("xcrun", &log)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                serde_json::from_slice::<Log>(&bytes).map_err(|error| error.to_string())
            });
        let issues = match read {
            Ok(log) => log.issues.unwrap_or_default(),
            Err(reason) => return format!("its log cannot be read: {reason}"),
        };
        if issues.is_empty() {
            return "its log names no problem".to_owned();
        }
        let mut told: Vec<String> = issues
            .iter()
            .take(LISTED)
            .map(|issue| match &issue.path {
                Some(path) => format!("{path}: {}", issue.message),
                None => issue.message.clone(),
            })
            .collect();
        if issues.len() > LISTED {
            told.push(format!("and {} more", issues.len() - LISTED));
        }
        told.join("; ")
    }
}

fn refused(reason: &str) -> BuildError {
    BuildError::Other(reason.to_owned())
}

/// A notary for the key [`app_store::key::sample`] makes, at a path of its own.
#[cfg(test)]
pub(crate) fn sample(issuer: Option<&str>) -> Notary {
    let dir = tempfile::tempdir().expect("temp dir");
    let (settings, _) = app_store::key::sample(dir.path(), issuer);
    Notary {
        key: "/project/AuthKey_2X9R4HXF34.p8".into(),
        settings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::apple_signing::testing::mac_plan;

    /// The tools a notarisation runs, answered from a list.
    fn run(notary: &Notary, answers: &[&str]) -> (BuildResult<()>, Vec<String>) {
        let mut answers = answers.iter();
        let mut ran = Vec::new();
        let ended = notary.notarise(
            Path::new("/stage/Notes.app"),
            Path::new("/stage"),
            &mut |program, args| {
                let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
                ran.push(format!("{program} {}", args.join(" ")));
                Ok(answers.next().expect("no more tools").as_bytes().to_vec())
            },
        );
        (ended, ran)
    }

    /// What Apple's service would refuse is refused before the compile: no
    /// account, no certificate, one of another kind, a key that is none. A
    /// certificate named by its hash is the service's to judge.
    #[test]
    fn a_bundle_the_service_would_refuse_is_not_built_for_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (settings, _) = app_store::key::sample(dir.path(), None);
        let resolved = |identity: Option<&str>, settings: Option<&Settings>| {
            Notary::resolve(&mac_plan(identity), settings, dir.path())
        };
        let developer_id = "Developer ID Application: Acme Inc (ABCDE12345)";
        let development = "Apple Development: Jane Doe (XYZ9876543)";
        assert_eq!(resolved(Some(developer_id), None), Err(Error::NoKey));
        assert_eq!(resolved(None, Some(&settings)), Err(Error::NotSigned));
        assert_eq!(resolved(Some("-"), Some(&settings)), Err(Error::NotSigned));
        assert_eq!(
            resolved(Some(development), Some(&settings)),
            Err(Error::OtherCertificate {
                name: development.to_owned()
            })
        );
        for identity in [developer_id, "0123456789ABCDEF0123456789ABCDEF01234567"] {
            assert_eq!(
                resolved(Some(identity), Some(&settings)),
                Ok(Notary {
                    key: dir.path().join("AuthKey_2X9R4HXF34.p8"),
                    settings: settings.clone(),
                })
            );
        }
        std::fs::remove_file(dir.path().join(&settings.key)).expect("removed");
        assert!(matches!(
            resolved(Some(developer_id), Some(&settings)),
            Err(Error::Key(_))
        ));
    }

    /// The bundle goes to the service as an archive that keeps its name, and
    /// is stapled only once the service took it.
    #[test]
    fn an_accepted_bundle_is_stapled() {
        let accepted = r#"{"id":"2efe2717","status":"Accepted","message":"Processing complete"}"#;
        let issuer = "57246542-96fe-1a63-e053-0824d011072a";
        for (issuer, named) in [
            (Some(issuer), format!(" --issuer {issuer}")),
            (None, String::new()),
        ] {
            let (ended, ran) = run(&sample(issuer), &["", accepted, ""]);
            ended.expect("notarised");
            assert_eq!(
                ran,
                [
                    "ditto -c -k --keepParent /stage/Notes.app /stage/notarise.zip".to_owned(),
                    format!(
                        "xcrun notarytool submit /stage/notarise.zip \
                         --key /project/AuthKey_2X9R4HXF34.p8 --key-id 2X9R4HXF34{named} \
                         --wait --timeout 2h --output-format json"
                    ),
                    "xcrun stapler staple /stage/Notes.app".to_owned(),
                ]
            );
        }
    }

    /// `notarytool` ends well for a bundle the service refused: the refusal is
    /// read from what it prints, and told with what the service found.
    #[test]
    fn a_refused_bundle_is_told_with_what_was_found() {
        let invalid = r#"{"id":"2efe2717","status":"Invalid"}"#;
        let one = r#"{"status":"Invalid","issues":[
            {"severity":"error","path":"Notes.app/Contents/MacOS/notes",
             "message":"The executable does not have the hardened runtime enabled."},
            {"severity":"error","path":null,"message":"Team is not yet configured."}]}"#;
        let many = format!(
            r#"{{"issues":[{}]}}"#,
            [r#"{"path":"a","message":"unsigned"}"#; 12].join(",")
        );
        for (log, said) in [
            (
                one,
                "Notes.app/Contents/MacOS/notes: The executable does not have the hardened runtime enabled.; Team is not yet configured.",
            ),
            (many.as_str(), "and 2 more"),
            (r#"{"issues":null}"#, "names no problem"),
            ("not JSON", "cannot be read"),
        ] {
            let (ended, ran) = run(&sample(None), &["", invalid, log]);
            let refused = ended.expect_err("refused").to_string();
            assert!(refused.contains("Invalid"), "{refused}");
            assert!(refused.contains(said), "{refused}");
            assert_eq!(ran.len(), 3, "nothing is stapled: {ran:?}");
            assert!(
                ran[2].starts_with("xcrun notarytool log 2efe2717 --key "),
                "{ran:?}"
            );
        }

        let (ended, ran) = run(&sample(None), &["", "In Progress"]);
        assert!(ended.is_err());
        assert_eq!(ran.len(), 2);
    }

    /// A tool that fails ends the notarisation with what it said, and no
    /// later one runs.
    #[test]
    fn a_tool_that_fails_ends_the_notarisation() {
        let accepted = r#"{"id":"2efe2717","status":"Accepted"}"#;
        for failing in 1..=3 {
            let mut ran = 0;
            let ended = sample(None).notarise(
                Path::new("/stage/Notes.app"),
                Path::new("/stage"),
                &mut |program, _| {
                    ran += 1;
                    if ran == failing {
                        return Err(refused(&format!("{program} failed")));
                    }
                    Ok(accepted.as_bytes().to_vec())
                },
            );
            let said = ended.expect_err("a failed tool").to_string();
            assert!(said.contains("failed"), "{said}");
            assert_eq!(ran, failing);
        }
    }
}
